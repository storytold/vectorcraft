//! Edit → Edit Colors → Recolor Artwork: list the colors of the selection (or of the art Select All
//! takes when nothing is selected), reduce them to rows of
//! similar colours, and remap each row to a new colour by a recolour method. Colours are keyed by
//! their identity ([`ColorKey`]: model and exact values), so a CMYK colour stays CMYK and two
//! colours that only look alike stay apart.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::cms::without_ink_table;
use vectorcraft_color::recolor::{
    ColorKey, GlobalAdjust, Method, Preserve, Rng, RowMap, WeighUnit, cluster, row_shares, same_color, same_ink, unrounded, weigh as weigh_rows,
};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::swatches::{node_colors, node_paints, override_paints};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::colorcmds::{NotChanged, Recolor, Scope, edit_if_changed, keeping_series_paint, left_out};
use super::colormgmt::ImageSampleSpace;
use super::{CommandSpec, Result, Session, always, bad, checked_ids_param, cmd, color_value, has_doc, index, str_param, switch_or, text_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "recolor.colors",
            "Artwork Colors",
            [],
            None,
            "{ids?: object ids (default: the selection, or with nothing selected the objects select.all takes, without the hidden and locked objects inside them)} → {colors: [{key: colour identity (\"rgb 255 0 0\", \"cmyk 0 100 100 0\", \"gray 40\", \"lab 55 60 -40\"), hex, count, swatch?: the global swatch it is linked to}]} unique colours used by the objects (fills, strokes, gradient stops, text, mesh points and the tiles of pattern fills and strokes), most used first",
            has_doc,
            colors
        ),
        cmd!(
            query "color.used",
            "Document Colors",
            [],
            None,
            "{selection?: true (false: the objects select.all takes, also while something is selected), limit?: n (only the n most used; default all)} → {colors: [{key, hex, color: the color in its own model ({model, …}), count, swatch?: the global swatch it is linked to (from its first linked use in paint order, a plain use before a gradient stop that mixes the swatch's ink with process inks; left out when only such stops link it), tint?: 0..100 to three decimals (the percent of that swatch's color the same use stores)}] as recolor.colors lists them, selection: true when they are the selection's, uses: the uses of every color, those past limit included} the unique colors of the selection, or with nothing selected or selection false of the objects select.all takes without the hidden and locked objects inside them, most used first; the selection is left as it is",
            has_doc,
            used
        ),
        cmd!(
            "recolor.apply",
            "Recolor Artwork",
            ["Edit", "Edit Colors"],
            None,
            "{map: rows [{from: [colour keys (recolor.colors) or \"#rrggbb\" (every colour shown as that hex); may be empty: an empty row recolours nothing, adds no library swatch and gives `group` no colour unless `added`], to: colour (hex, key, {c,m,y,k} or {l,a,b}) | null (in from, to and groupColors, #rrggbbaa and #rgba are refused), exclude?: false (the row's colours are kept), tint?: 100 (percent; with limitTo or swatch, art linked to the global or spot swatch the new color is takes this share of its tint), added?: false (an empty row's new color is a color added to `group`), swatch?: {name, library?: swatch library id or name; \"document\" (default)} (the swatch the new color was picked from: of the swatches with the name, the first with the row's new color (as a color key); while it is a global or spot swatch and there is no globalAdjust (or limitTo is given), the row's art takes the swatch as with limitTo, linked to it at its tints; a process swatch, or a swatch or library that is not there, links nothing; with limitTo the library's swatch of the row's new color comes first; a global swatch of `group` that is rewritten with another color links nothing, and the row's art keeps the row's new color; a null `swatch` is no swatch, and any other `swatch` that is not {name, library?} is an error)}] | {\"key or #rrggbb\": colour, …} (one row per colour), method?: \"exact\" (default)|\"preserveTints\"|\"scaleTints\"|\"tintsShades\"|\"hueShift\" (how a row's colours take its new colour, relative to the row's darkest, average or most saturated colour), limitTo?: swatch library id or name; or \"document\" (the document's swatches): new colours snap to its nearest colour, group?: colour group to rewrite, groupColors?: [colour | null | \"keep\"] (what the color swatches of `group` are rewritten with, in order: a gradient, pattern or None swatch keeps its place and paint; a null removing the color swatch at its place and \"keep\" leaving that swatch its colour, without the Global Adjust (past the color swatches it adds nothing); default: the new colors of the rows with current colors, in order, then those of the empty rows with `added`, excluded rows left out), rename?: the group's new name, model?: \"keep\" default | \"new\" (the new colour's own model, so a CMYK colour replacing RGB art gives CMYK art) | \"document\" (the document's colour mode), includeImages?: true, includePatterns?: true, globalAdjust?: {saturation?: 0, brightness?: 0, temperature?: 0, luminosity?: 0} (Global Adjust: percent from -100 to 100, 0 changes nothing; every colour a row that isn't excluded recolours, and the group's new colours, take the same change after the row's new colour: saturation scales HSB saturation by 1 + saturation/100, brightness moves HSB brightness that share of the way to full or to black, temperature adds 0.2 × temperature/100 to red and takes it from blue, luminosity moves Lab lightness that share of the way to 100 or 0 keeping a and b; with limitTo each row's new colour takes the change before it snaps to the library)} recolour the selection (gradients, text, meshes, image pixels and pattern tiles included; each new colour keeps the model of the one it replaces unless `model` says otherwise, except a library swatch's with limitTo: art takes the swatch itself, linked to a global or spot colour at its tints, and the swatch joins the document's swatches; art linked to a global swatch of `group` that is rewritten with its row's new color stays linked to it, at its tint, unless the row converts the color into the art's model; other recolored art, and art in a row linked to a global swatch of `group` that is rewritten with another color, keeps its row's new color and loses its swatch link) and the group, as one undo step (none when nothing changes). A colour its row leaves as it is (its colour key stays the same) keeps its stored value, tint and swatch link, unless the row links it to a swatch at another tint or to another swatch, or `group` rewrites its swatch with another colour, and it is not counted in `changed` while it keeps them. On a path directly in a graph series, the graph also stores the new paint of the topmost visible fill and stroke, and on a graph label the new paint of its characters and rows for every label of its kind, and on a graph's axis line, tick mark or radar ring its rows for every line of its kind (docs/mcp.md) → {changed, swatches: [names added to the document's swatches], swatchesNotFound?: [names of rows' `swatch` that are not there, which linked nothing], relinked?: with group, the other paints linked to its global swatches that took their new colors, note?: set when a colour kept a model other than its new colour's (see model), notChanged: {locked, hidden} (as edit.colors.invert), warning?: set when notChanged counts any object}",
            has_doc,
            apply
        ),
        cmd!(
            query "recolor.reduce",
            "Reduce Colors",
            [],
            None,
            "{colors?: n (rows; default: one per colour, with the tints of a global swatch in its row), method?: as recolor.apply; default scaleTints (picks each row's colour), preserve?: {white?: true, black?: true, grays?: false} (left out of the rows), limitTo?: as recolor.apply (new colours snap to it), ids?: as recolor.colors} group the colors of the objects (default: as recolor.colors) into rows of similar colours (k-means in Lab, weighted by use) → {map: [{from: [keys, the row's colour first], to: key}], preserved: [keys], method}",
            has_doc,
            reduce
        ),
        cmd!(
            query "recolor.randomize",
            "Randomize Colors",
            [],
            None,
            "{map: rows as recolor.apply (an excluded row, or a row whose from is empty, keeps its new color), order?: true (shuffle the new colours among the rows that aren't excluded and hold current colors), saturationBrightness?: false (random saturation and brightness, hue kept), seed?: 0} → {map: the rows with their new colours as keys; a row's tint and swatch move with its new color and are dropped when the color changes}",
            always,
            randomize
        ),
        cmd!(
            query "recolor.pickTheme",
            "Color Theme Picker",
            [],
            None,
            "{picks: [{at: [x, y]} (a click: the object a Selection tool click there takes, with everything inside it) | {rect: [x0, y0, x1, y1]} (a marquee: every painted object it touches, and the part of each image inside it)] (1 to 256, in document points), colors?: 5 (1 to 64), hideTemplates?: false (true: template layers are left out, those in pattern tiles, symbols and mask art too, as View > Hide Template hides them; past 4,000,000 objects made to measure blends, envelopes and repeats without them, such an object is measured with them)} → {colors: [colour keys, the most used first], objects: the number of objects read, clipWorkLimited: true when artwork is left out because of the clipping visibility work limit or because clipping paths cross too often to combine} the colour palette of the art picked, for Recolor Artwork's Color Theme Picker: visible fills and strokes, gradient stops, text, mesh points, pattern tiles (with the patterns they use), the art of symbol instances (placed through their 9-slice guides), the colorize colour of an image it applies to and other images' pixels (at most 65,536 pixels of each pick of an image, spread evenly, and 1,048,576 pixels of at most 64 images in all; pixels less than half opaque and images that can't be decoded are left out). In a clip group, or under an opacity mask that clips, only what shows inside the clipping path or the mask art is read; a blend, envelope or repeat a marquee touches is read whole. The symbol instances read place at most 16,000,000 objects in all (an instance whose art would pass that is left out), clipping visibility checks share a limit of 4,000,000 path elements (artwork past that limit, or inside nested clipping paths that cross too often to combine, is left out and clipWorkLimited is true), and the pixels read inside clip groups are tested against at most 4,000,000 clipping-path elements in all (the picks of an image inside clip groups that would pass that are left out). Hidden or fully transparent objects and fill or stroke items are left out; locked objects are read. Each object read weighs the same, shared among its colours (an image's among its pixels; the vector art a symbol instance places counts as one object, each image it places on its own); similar colours merge (k-means in Lab) into at most `colors`, each shown by its most used colour in its own model. Picks that touch no art give no colours. Changes nothing",
            has_doc,
            pick_theme
        ),
        cmd!(
            query "recolor.weigh",
            "Prominent Colors",
            [],
            None,
            "{map: rows [{from, to, …}] or {current: new} as recolor.apply, weights?: [numbers ≥ 0, one per row; an excluded row's is ignored, and at least one other must be above 0], ids?: as recolor.colors} → {map: the rows as given, each with its current colours (from) moved as below, shares: [one per row: its percent of the uses (recolor.colors' count) of the current colours of the rows that aren't excluded; 0 for an excluded row]} for Recolor Artwork's Prominent Colors (VectorCraft's own rule): without weights the rows stay as they are. With weights, current colours move one at a time between the rows that aren't excluded and have a new colour (to), while a move brings each row's share of the uses nearer its share of the weights, first the colour nearest in Lab to the first colour of the row it goes to compared with the row it leaves; a row's first colour stays in it, the tints of one global swatch in a row move together, a colour that another row with a new colour lists first stays where it is, the other rows with a new colour drop their entries for a colour that moves, and a use counts for the row recolor.apply recolors it with (rows with a new colour first, an exact colour before a hex one, the first row that lists it), else for the first other row that isn't excluded and lists it. The colours that can move are compared with the rows at most 50,000,000 times in all, and when they times the rows that aren't excluded pass that, none move. Changes nothing",
            has_doc,
            weigh
        ),
    ]
}

/// The pixels one read of an image by the Color Theme Picker takes, at most, the pixels all its
/// reads share, and the images one pick reads, at most.
const THEME_PIXELS: usize = 65_536;
const THEME_TOTAL_PIXELS: usize = 1 << 20;
const MAX_THEME_IMAGES: usize = 64;
/// The image reads one pick queues, at most.
const MAX_THEME_READS: usize = 4096;
/// The stroke segments the opacity masks one pick reads are outlined along, at most.
const MASK_OUTLINE_SEGMENTS: usize = 20_000;
/// The clipping-path elements scanned to find whether artwork shows through clip groups,
/// and the clipping-path elements the pixels of their images are tested against, at most.
const THEME_WORK: usize = 4_000_000;
/// The picks one `recolor.pickTheme` takes, and the colours it gives, at most.
const MAX_PICKS: usize = 256;
const MAX_THEME_COLORS: u64 = 64;
/// The objects the Color Theme Picker reads through, one inside another, at most.
const MAX_THEME_DEPTH: usize = 256;

/// A pick of the Color Theme Picker: a click at a point or a marquee.
enum Pick {
    At(Point),
    Area(Rect),
}

impl Pick {
    /// `{at: [x, y]}` or `{rect: [x0, y0, x1, y1]}`, finite numbers.
    fn param(v: &Value, cmd: &str) -> Result<Self> {
        let numbers = |a: &Value, n: usize| -> Option<Vec<f64>> {
            let a = a.as_array().filter(|a| a.len() == n)?;
            a.iter().map(|x| x.as_f64().filter(|x| x.is_finite())).collect()
        };
        match (v.get("at"), v.get("rect")) {
            (Some(at), None) => {
                numbers(at, 2).map(|p| Pick::At(Point::new(p[0], p[1]))).ok_or_else(|| bad(cmd, format!("`at` must be [x, y] (got {at})")))
            }
            (None, Some(r)) => numbers(r, 4)
                .map(|r| Pick::Area(Rect::new(r[0], r[1], r[2], r[3]).abs()))
                .ok_or_else(|| bad(cmd, format!("`rect` must be [x0, y0, x1, y1] (got {r})"))),
            _ => Err(bad(cmd, format!("each pick is {{at: [x, y]}} or {{rect: [x0, y0, x1, y1]}} (got {v})"))),
        }
    }
}

/// A filled region: its outline and fill rule.
type Region = (craft_geom::BezPath, craft_geom::FillRule);

/// An image the Color Theme Picker reads: its pixels, where it lies, the marquee it is read in
/// (`None`: all of it) and the region the clip groups around it show (`None`: unclipped). An
/// image its colorize paint applies to ([`vectorcraft_doc::ImageBlob::takes_colorize`]) gives that
/// paint's colours where a pixel read shows ink (opaque and darker than white).
#[derive(Clone)]
struct ImageRead<'a> {
    blob: &'a vectorcraft_doc::ImageBlob,
    /// Pixel space to the page: the image's transform, or a distorted image's projective map.
    map: craft_geom::Homography,
    size: (f64, f64),
    area: Option<Rect>,
    clip: Option<Vec<Region>>,
    colorize: Option<Vec<Color>>,
}

/// A pattern's colours, the image reads of its tiles, and the depth its tiles were read at when
/// [`MAX_THEME_DEPTH`] cut them short.
type PatternRead<'a> = (Vec<Color>, Vec<ImageRead<'a>>, Option<usize>);

/// The colours the Color Theme Picker has read: each object weighs 1, shared among its colours.
struct Theme<'a> {
    d: &'a Document,
    boxes: vectorcraft_doc::SymbolBoxes<'a>,
    samples: Vec<(Color, f32)>,
    /// The images to read, each image decoded once for all its reads ([`Self::read_images`]),
    /// and the images they read.
    images: Vec<ImageRead<'a>>,
    blobs: std::collections::HashSet<*const vectorcraft_doc::ImageBlob>,
    /// What the clip groups being read show, in document space: the union of these regions
    /// (none: nothing shows); `None` outside clip groups. Subpaths are closed as clipping fills them.
    clip: Option<Vec<Region>>,
    /// The box that the clipping regions around the art being read have in common when they cannot be
    /// combined. `clip` is empty then, and art that meets this box may be left out wrongly.
    refused: Option<Rect>,
    /// The colours of the patterns read so far (with the depth their tiles were read at when
    /// [`MAX_THEME_DEPTH`] cut them short), and the patterns whose tiles are being read.
    pattern_colors: HashMap<String, PatternRead<'a>>,
    pattern_stack: Vec<String>,
    /// Whether art was left out for passing [`MAX_THEME_DEPTH`].
    cut: bool,
    /// The clipping-path elements charged by [`Self::shows`].
    work: std::cell::Cell<usize>,
    /// Whether artwork was left out because its clipping visibility took more work than the budget has, or
    /// because its clipping regions cannot be combined.
    clip_work_limited: std::cell::Cell<bool>,
    /// The objects the symbol instances read have placed, of [`vectorcraft_doc::MAX_SYMBOL_NODES`]
    /// ([`vectorcraft_doc::charge_symbol_art`]).
    symbol_nodes: u64,
    /// The object isolated in isolation mode.
    scope: Option<NodeId>,
    /// Template layers are hidden (View > Hide Template): their art is not read.
    hide_templates: bool,
    /// The objects [`Self::without_templates`] may still make to measure art.
    template_nodes: usize,
    /// The document that symbol instances are measured by ([`Self::measuring_by`]).
    measured: &'a Document,
    /// The stroke segments opacity masks may still be outlined along ([`mask_regions`]).
    mask_budget: usize,
    objects: usize,
}

/// Close filled boundaries once so box and stroke-distance tests include implicit closing edges.
fn closed_regions(mut regions: Vec<Region>) -> Vec<Region> {
    for (bp, _) in &mut regions {
        let mut path = craft_geom::PathData::from_bezpath(bp);
        path.subpaths.iter_mut().for_each(|sp| sp.closed = true);
        *bp = path.to_bezpath();
    }
    regions
}

/// The box around `regions`, or `None` when there are none.
fn region_bounds(regions: &[Region]) -> Option<Rect> {
    use craft_geom::kurbo::Shape;
    regions.iter().map(|(bp, _)| bp.bounding_box()).reduce(|a, b| a.union(b))
}

/// The region both `a` and `b` (each a union of regions) cover, filled non-zero. `None` when their
/// outlines cross too often to combine.
fn intersect_regions(a: &[Region], b: &[Region]) -> Option<Vec<Region>> {
    if a.is_empty() || b.is_empty() {
        return Some(vec![]);
    }
    let paths: Vec<craft_geom::PathData> = a.iter().chain(b).map(|(bp, _)| craft_geom::PathData::from_bezpath(bp)).collect();
    let inputs: Vec<(&craft_geom::PathData, craft_geom::FillRule)> = paths.iter().zip(a.iter().chain(b)).map(|(p, (_, rule))| (p, *rule)).collect();
    let split = a.len();
    let both = craft_pathops::try_boolean_n(&inputs, |inside| inside.iter().any(|i| *i < split) && inside.iter().any(|i| *i >= split)).ok()?;
    Some(if both.subpaths.is_empty() { vec![] } else { vec![(both.to_bezpath(), craft_geom::FillRule::NonZero)] })
}

impl<'a> Theme<'a> {
    fn new(d: &'a Document) -> Self {
        Self {
            d,
            boxes: d.symbol_boxes(),
            samples: vec![],
            images: vec![],
            blobs: std::collections::HashSet::new(),
            clip: None,
            refused: None,
            pattern_colors: HashMap::new(),
            cut: false,
            pattern_stack: vec![],
            work: std::cell::Cell::new(0),
            clip_work_limited: std::cell::Cell::new(false),
            symbol_nodes: 0,
            scope: None,
            hide_templates: false,
            template_nodes: vectorcraft_doc::live::MAX_GENERATED,
            measured: d,
            mask_budget: MASK_OUTLINE_SEGMENTS,
            objects: 0,
        }
    }

    /// Measure symbol instances by the symbols of `measured`.
    fn measuring_by(self, measured: &'a Document) -> Self {
        Self { boxes: measured.symbol_boxes(), measured, ..self }
    }

    fn add(&mut self, colors: Vec<Color>) {
        if colors.is_empty() {
            return;
        }
        let w = 1.0 / colors.len() as f32;
        self.samples.extend(colors.into_iter().map(|c| (c, w)));
        self.objects += 1;
    }

    /// Read the images queued, each image's pixels decoded once, as colours: the pixels a read
    /// gives that fall in one cell of 16 levels a channel merge into their average, weighted by how
    /// many there are, and the cells of all the reads add up, so the images give at most 16³
    /// colours. Images that can't be decoded give none. The first [`MAX_THEME_IMAGES`] images
    /// are read, and all the reads share [`THEME_TOTAL_PIXELS`] pixels (each read at least one, at
    /// most [`THEME_PIXELS`]). The pixels read inside clip groups are tested against
    /// [`THEME_WORK`] clipping-path elements in all; the reads of an image inside clip groups
    /// that would pass it are left out. Gives the clipping-path elements tested.
    fn read_images(&mut self) -> usize {
        let reads = std::mem::take(&mut self.images);
        // The reads of each image, in the order its first read came.
        let mut by_image: Vec<(*const vectorcraft_doc::ImageBlob, Vec<&ImageRead>)> = vec![];
        for r in &reads {
            let key: *const vectorcraft_doc::ImageBlob = r.blob;
            match by_image.iter().position(|(k, _)| *k == key) {
                Some(i) => by_image[i].1.push(r),
                None if by_image.len() < MAX_THEME_IMAGES => by_image.push((key, vec![r])),
                None => {}
            }
        }
        let count: usize = by_image.iter().map(|(_, g)| g.len()).sum();
        let budget = (THEME_TOTAL_PIXELS / count.max(1)).clamp(1, THEME_PIXELS);
        // Identical byte bins can represent different colors in display and raw working RGB.
        let mut pixels: HashMap<([u8; 3], ImageSampleSpace), ([f64; 3], f64)> = HashMap::new();
        // The clipping-path elements the pixels read have been tested against.
        let tested = std::cell::Cell::new(0usize);
        let elements =
            |r: &ImageRead| r.clip.as_ref().map_or(0, |rs| rs.iter().map(|(bp, _)| bp.elements().len().max(1)).fold(0, usize::saturating_add));
        for (_, mut group) in by_image {
            // Each pixel sampled for a read inside clip groups is tested against its clipping
            // regions: the clipped reads of one image take at most `clipped` pixels each, so all
            // of them keep within the work left, and the other reads take `budget`. When the work
            // left can't test one pixel of each, the clipped reads are kept in order while their
            // pixel fits, and the rest are left out.
            let left = THEME_WORK.saturating_sub(tested.get());
            if group.iter().map(|r| elements(r)).fold(0, usize::saturating_add) > left {
                let mut room = left;
                group.retain(|r| {
                    let c = elements(r);
                    let fits = c <= room;
                    room = room.saturating_sub(if fits { c } else { 0 });
                    fits
                });
            }
            let cost = group.iter().map(|r| elements(r)).fold(0, usize::saturating_add);
            let clipped = left.checked_div(cost).map_or(budget, |w| budget.min(w));
            if group.is_empty() {
                continue;
            }
            let keeps: Vec<Box<dyn Fn(f64, f64) -> bool + '_>> = group
                .iter()
                .map(|r| {
                    let (map, (w, h), area, clip, cost, tested) = (r.map, r.size, r.area, &r.clip, elements(r), &tested);
                    Box::new(move |u: f64, v: f64| {
                        let Some(p) = map.apply(Point::new(u * w, v * h)) else { return false };
                        area.is_none_or(|a| a.contains(p))
                            && clip.as_ref().is_none_or(|rs| {
                                tested.set(tested.get().saturating_add(cost));
                                rs.iter().any(|(bp, rule)| craft_geom::hit::fill_contains(bp, *rule, p))
                            })
                    }) as Box<dyn Fn(f64, f64) -> bool + '_>
                })
                .collect();
            let picks: Vec<vectorcraft_doc::PixelPick> = group
                .iter()
                .zip(&keeps)
                .map(|(r, keep)| {
                    use craft_geom::kurbo::Shape;
                    let (w, h) = r.size;
                    let inv = r.map.inverse();
                    // The box sampled: the marquee, cut to the clipping paths' bounds, so a small
                    // region a clip shows of a large image is still sampled densely.
                    let clip_box = r.clip.as_ref().map(|rs| rs.iter().map(|(bp, _)| bp.bounding_box()).reduce(|a, b| a.union(b)).unwrap_or_default());
                    let region = match (r.area, clip_box) {
                        (Some(a), Some(c)) => Some(a.intersect(c)),
                        (a, c) => a.or(c),
                    };
                    // A region that crosses a distorted image's horizon has no box: the whole
                    // image is sampled, and `keep` tests each pixel.
                    let box_uv = region.zip(inv).and_then(|(a, inv)| {
                        let uv: Vec<Point> = [(a.x0, a.y0), (a.x1, a.y0), (a.x0, a.y1), (a.x1, a.y1)]
                            .into_iter()
                            .map(|(x, y)| inv.apply(Point::new(x, y)))
                            .collect::<Option<_>>()?;
                        let low = |f: fn(&Point) -> f64| uv.iter().map(f).fold(f64::INFINITY, f64::min);
                        let high = |f: fn(&Point) -> f64| uv.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
                        Some([low(|p| p.x) / w, low(|p| p.y) / h, high(|p| p.x) / w, high(|p| p.y) / h])
                    });
                    (box_uv, if r.clip.is_some() { clipped } else { budget }, keep.as_ref())
                })
                .collect();
            let Some((each, profile, model)) = group[0].blob.sample_pixels_with_profile(&picks) else { continue };
            let profile = vectorcraft_doc::source_icc::SampleProfile::resolve(profile.as_deref(), model == vectorcraft_color::cms::ProfileKind::Rgb);
            let space = ImageSampleSpace::from_working(profile.uses_working_rgb());
            let mut scratch = vectorcraft_doc::source_icc::Scratch::default();
            for (mut px, read) in each.into_iter().zip(&group) {
                if let Some(colors) = &read.colorize {
                    // Ink: an opaque pixel darker than white takes the colorize paint.
                    if !colors.is_empty() && px.iter().any(|p| p[3] >= 128 && p[..3].iter().any(|v| *v < 255)) {
                        let w = 1.0 / colors.len().max(1) as f32;
                        self.samples.extend(colors.iter().map(|c| (*c, w)));
                        self.objects += 1;
                    }
                    continue;
                }
                profile.convert_rgba(&mut px, &mut scratch);
                let mut cells: HashMap<[u8; 3], ([u64; 3], u64)> = HashMap::new();
                for [r, g, b, _] in px.into_iter().filter(|p| p[3] >= 128) {
                    let cell = cells.entry([r >> 4, g >> 4, b >> 4]).or_default();
                    for (sum, v) in cell.0.iter_mut().zip([r, g, b]) {
                        *sum += u64::from(v);
                    }
                    cell.1 += 1;
                }
                let total: u64 = cells.values().map(|c| c.1).sum();
                if total == 0 {
                    continue;
                }
                for (key, (sum, n)) in cells {
                    let cell = pixels.entry((key, space)).or_default();
                    for (acc, s) in cell.0.iter_mut().zip(sum) {
                        *acc += s as f64 / total as f64;
                    }
                    cell.1 += n as f64 / total as f64;
                }
                self.objects += 1;
            }
        }
        let mut cells: Vec<_> = pixels.into_iter().collect();
        // The same order on every run.
        cells.sort_unstable_by_key(|c| c.0);
        for ((_, space), (sum, w)) in cells {
            let [r, g, b] = sum.map(|s| (s / w).round().clamp(0.0, 255.0) as u8);
            self.samples.push((space.color([r, g, b].map(|v| f32::from(v) / 255.0)), w as f32));
        }
        tested.get()
    }

    /// Read `n` and everything visible inside it: each image (its part inside `area` when given,
    /// and inside the clipping paths around it) and each other object with colours of its own
    /// (that touches `area` when given, and shows inside the clipping paths around it). The art a
    /// symbol instance shows (with a dynamic instance's own paints), placed where the instance
    /// draws it, and the objects a blend, an envelope or a repeat draws elsewhere than they lie,
    /// are read whole when the instance or the live object touches `area`. `depth` counts the
    /// objects passed through: deeper art is left out. An enabled opacity mask that clips (and is
    /// not inverted) shows the object only where its mask art is lighter than black
    /// ([`mask_regions`]), as a clip group would.
    fn read(&mut self, n: &Node, area: Option<Rect>, depth: usize) {
        // Hidden and fully transparent objects and guides show nothing, whatever masks them.
        if !n.visible || n.opacity <= 0.0 || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
            return;
        }
        // A blend, envelope or repeat still holds its template layers, whose boxes place its art.
        if self.hide_templates && n.is_template() {
            return;
        }
        let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled && m.clip && !m.invert) else {
            return self.read_unmasked(n, area, depth);
        };
        let art = self.without_templates(&mask.art);
        let regions = closed_regions(mask_regions(&art, &mut self.mask_budget));
        let outer = (self.clip.clone(), self.refused);
        self.clip_to(regions);
        self.read_unmasked(n, area, depth);
        (self.clip, self.refused) = outer;
    }

    /// `n` as the view draws it: without the template layers in it while the view hides them
    /// ([`without_template_layers`]).
    fn without_templates<'n>(&mut self, n: &'n Node) -> Cow<'n, Node> {
        let art = if self.hide_templates { without_template_layers(self.d, n, &mut self.template_nodes) } else { None };
        art.map_or(Cow::Borrowed(n), Cow::Owned)
    }

    /// [`Self::read`] without `n`'s opacity mask.
    fn read_unmasked(&mut self, n: &Node, area: Option<Rect>, depth: usize) {
        if depth > MAX_THEME_DEPTH {
            self.cut = true;
            return;
        }
        // The object to measure, where its own box counts: a live object, or a layer or group that paints.
        let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
        let moved = self.refused.is_some() && moves_members(n);
        let measures = (area.is_some() || self.clip.is_some()) && (live || moved || !n.appearance.items.is_empty());
        let drawn = if measures { self.without_templates(n) } else { Cow::Borrowed(n) };
        let touches = area.is_none_or(|r| self.touches(&drawn, r));
        match &n.kind {
            NodeKind::Image(im) => {
                if !touches {
                    return;
                }
                // A document keeps its images' pixels in its image store.
                let Some(blob) = self.d.images.get(&im.key) else { return };
                // An image with a colorize paint shows that paint's color, not its own pixels;
                // other paints its appearance has (with effects that draw them) count as well.
                let colorized = n.extras().colorize.is_some() && blob.takes_colorize();
                let own = if colorized || n.extras().colorize.is_none() {
                    self.own(n, true, depth)
                } else {
                    // A colorize paint the image does not take (a linked image's preview)
                    // shows nothing.
                    let mut plain = n.clone();
                    plain.extras_mut().colorize = None;
                    self.own(&plain, true, depth)
                };
                let colorize = if colorized {
                    self.note_refused(n, area);
                    Some(own)
                } else {
                    if self.shows(n, area) {
                        self.add(own);
                    }
                    None
                };
                let size = (f64::from(im.width.max(1)), f64::from(im.height.max(1)));
                // A distorted image's pixels are where its projective map puts them.
                let map = n.image_map().unwrap_or_else(|| craft_geom::Homography::from_affine(im.xf));
                self.queue_image(ImageRead { blob, map, size, area, clip: self.clip.clone(), colorize });
                return;
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                if touches
                    && self.shows(n, area)
                    && let Some(s) = self.d.symbols.iter().find(|s| s.name == *symbol)
                {
                    // The art as the instance places it: through the symbol's 9-slice guides when
                    // it has them, else by the instance's transform. All the instances read share
                    // one limit on the objects they place, counted as the renderer counts them: an
                    // instance whose art would pass it shows nothing and is left out.
                    // The art shows whatever its root's visibility.
                    let shown = vectorcraft_doc::symbol_overrides::root_shown(&s.art);
                    let dynamic = (!n.extras().symbol_overrides.is_empty()).then(|| vectorcraft_doc::symbol_overrides::dynamic_art(&s.art, n));
                    let (d, art) = (self.d, dynamic.as_ref().unwrap_or(&shown));
                    let placed = match d.symbol_slice_map(symbol, *xf) {
                        Some(m) => vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, m.most_placed(art, d), || {
                            let placed = d.place_symbol_art(symbol, art, *xf);
                            let n = placed.as_ref().map_or(0, |a| a.count_with_masks() as u64);
                            (placed, n)
                        }),
                        None => {
                            let count = art.count() as u64;
                            vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, count, || (d.place_symbol_art(symbol, art, *xf), count))
                        }
                    };
                    let Some(Some(placed)) = placed else { return };
                    // The box of an instance placed through 9-slice guides still counts the hidden
                    // template layers, which the guides cut: its placed art is measured without them.
                    if (area.is_some() || self.clip.is_some()) && d.symbol_nine_slice(symbol).is_some() {
                        let drawn = self.without_templates(&placed);
                        // The box of art without template layers is right as it is: another check
                        // would only take from the clipping work the picks share.
                        if matches!(drawn, Cow::Owned(_)) && (area.is_some_and(|r| !self.touches(&drawn, r)) || !self.shows(&drawn, area)) {
                            return;
                        }
                    }
                    // The instance's own paints; its overrides show in its art.
                    let own = self.own(n, false, depth);
                    self.add(own);
                    // The vector art counts as one object, each of its colours once, so an
                    // object the 9-slice guides cut into several copies does not count more.
                    // Each image placed is read on its own, as images are elsewhere.
                    let (samples, objects) = (self.samples.len(), self.objects);
                    self.read(&placed, None, depth + 1);
                    let added = self.samples.split_off(samples);
                    self.objects = objects;
                    let mut seen = std::collections::HashSet::new();
                    let colors: Vec<Color> = added.into_iter().map(|(c, _)| c).filter(|c| seen.insert(ColorKey::of(c))).collect();
                    self.add(colors);
                }
                return;
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
                if touches && self.shows(&drawn, area) {
                    let own = self.own(n, true, depth);
                    self.add(own);
                    // The copies are drawn elsewhere than the objects lie: the clipping paths
                    // around the live object, tested above, do not apply to the objects.
                    let clip = self.clip.take();
                    for c in n.children().into_iter().flatten() {
                        self.read(c, None, depth + 1);
                    }
                    self.clip = clip;
                }
                return;
            }
            _ => {}
        }
        if touches && self.shows(&drawn, area) {
            let own = self.own(n, true, depth);
            self.add(own);
        }
        // A compound path's members are its geometry: the compound paints them.
        if matches!(n.kind, NodeKind::Compound { .. }) {
            return;
        }
        let refused = self.refused;
        if moved {
            // The members are drawn elsewhere than they lie: `shows` has reported them with the group.
            self.refused = None;
        }
        // A clip group's clipping path paints whole, over the art it clips: it is read in the
        // marquee as given and under the clip groups around it alone.
        let clip_at = n.clipping_path_index();
        let clip_child = n.clipping_path();
        if let Some(first) = clip_child {
            self.read(first, area, depth + 1);
        }
        // Use the same glyph outlines, fill rules and evaluated effects as rendering. The
        // marquee stays unchanged; `shows` intersects it with this precise clipping region.
        let outer = (self.clip.clone(), refused);
        if let Some(first) = clip_child {
            self.clip_to(closed_regions(vectorcraft_render::effects::clip_outline(first).into_iter().collect()));
        }
        // A Shaper Group's original shapes, which the group keeps but does not show, are left out.
        for (i, c) in n.children().into_iter().flatten().enumerate().filter(|&(i, _)| clip_at != Some(i)) {
            if !vectorcraft_doc::hit::shaper_hides(n, i, self.scope) {
                self.read(c, area, depth + 1);
            }
        }
        (self.clip, self.refused) = outer;
    }

    /// Clips to `regions` within the clipping region around them. Regions that cannot be combined clip
    /// everything away, and [`Self::note_refused`] reports the art that this leaves out.
    fn clip_to(&mut self, regions: Vec<Region>) {
        let Some(outer) = &self.clip else {
            self.clip = Some(regions);
            return;
        };
        let both = intersect_regions(outer, &regions);
        let around = if both.is_none() { region_bounds(outer) } else { self.refused };
        self.refused = around.zip(region_bounds(&regions)).filter(|(a, b)| a.overlaps(*b)).map(|(a, b)| a.intersect(b));
        self.clip = Some(both.unwrap_or_default());
    }

    /// Notes that the palette is incomplete when `n` paints, in `area` when given, where the clipping
    /// regions around it may show it but cannot be combined. `n` is measured where its effects draw it. A
    /// group or layer whose effects move its members counts with them, each measured on its own
    /// ([`Self::member_paints_in`]), or all as one when its effects make too many copies to measure.
    fn note_refused(&self, n: &Node, area: Option<Rect>) {
        use vectorcraft_render::{effects, measured_within_limit, painted_bounds_past_limit, painted_bounds_within_limit};

        let Some(refused) = self.refused.filter(|_| !self.clip_work_limited.get()) else { return };
        let Some(region) = area.map_or(Some(refused), |r| r.overlaps(refused).then(|| r.intersect(refused))) else { return };
        let meets = |b: Rect| b.overlaps(region);
        let left_out = if moves_members(n) {
            measured_within_limit(&self.boxes, n, |boxes, n| {
                let art = effects::measuring_three_d_members(|| effects::drawn_container(Some(boxes.document()), n));
                self.member_paints_in(boxes, art.as_ref().unwrap_or(n), region)
            })
            .unwrap_or_else(|| holds_paint(n) && painted_bounds_past_limit(&self.boxes, n).is_some_and(meets))
        } else {
            paints_itself(n) && painted_bounds_within_limit(&self.boxes, n).is_some_and(meets)
        };
        if left_out {
            self.clip_work_limited.set(true);
        }
    }

    /// Does `n`, or a visible object in it, paint in `region`? The members of a group or layer are measured
    /// one by one, those of a clip group inside its clipping path. A group or layer with paints, or with
    /// effects that move its members, is measured as one object. The shadows and glows of other groups and
    /// layers do not count: the theme reads no colors from them.
    fn member_paints_in(&self, boxes: &vectorcraft_doc::SymbolBoxes, n: &Node, region: Rect) -> bool {
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if !container || paints_itself(n) || moves_members(n) {
            return holds_paint(n) && vectorcraft_render::painted_bounds_with(boxes, n).is_some_and(|b| b.overlaps(region));
        }
        if !n.visible || n.opacity <= 0.0 {
            return false;
        }
        let clip_at = n.clipping_path_index();
        let clipped = match n.clipping_path() {
            Some(clip) => vectorcraft_render::effects::clip_outline(clip)
                .and_then(|outline| region_bounds(&[outline]))
                .filter(|b| b.overlaps(region))
                .map(|b| b.intersect(region)),
            None => Some(region),
        };
        n.children().into_iter().flatten().enumerate().filter(|&(i, _)| !vectorcraft_doc::hit::shaper_hides(n, i, self.scope)).any(|(i, c)| {
            let shown = if clip_at == Some(i) { Some(region) } else { clipped };
            shown.is_some_and(|r| self.member_paints_in(boxes, c, r))
        })
    }

    /// Reserve clipping work before scanning geometry. Unchecked artwork contributes no colors.
    fn charge_clip_work(&self, cost: usize) -> bool {
        if cost > THEME_WORK.saturating_sub(self.work.get()) {
            self.clip_work_limited.set(true);
            return false;
        }
        self.work.set(self.work.get() + cost);
        true
    }

    /// Does `n` show inside the region the clip groups around it show, in `area` when given? Its
    /// box (cut to `area`) meets a region of it: the region's outline crosses the box, or a point
    /// on a 9 × 9 grid over the part of the box inside the region's bounds lies in the region.
    fn shows(&self, n: &Node, area: Option<Rect>) -> bool {
        use craft_geom::kurbo::Shape;
        let Some(regions) = &self.clip else { return true };
        let Some(b) = n.visual_bounds_with(&self.boxes) else { return false };
        let b = area.map_or(b, |r| b.intersect(r));
        let valid = |r: &Rect| r.width() >= 0.0 && r.height() >= 0.0;
        if !valid(&b) {
            return false;
        }
        if regions.is_empty() {
            self.note_refused(n, area);
            return false;
        }
        // Reserve the region scan itself, including bounding boxes, before inspecting geometry.
        // Stop charging as soon as a region cannot fit, so exhausted picks do constant work.
        let mut cost: usize = 0;
        for (bp, _) in regions {
            let elements = bp.elements().len().max(1);
            if !self.charge_clip_work(elements) {
                return false;
            }
            cost += elements;
        }
        // These are evaluated regions, including glyph outlines and mask effects.
        if !regions.iter().any(|(bp, rule)| {
            let g = b.intersect(bp.bounding_box());
            valid(&g)
                && (craft_geom::hit::fill_contains(bp, *rule, g.center())
                    || craft_geom::hit::intersects_rect(&craft_geom::PathData::from_bezpath(bp), b))
        }) {
            return false;
        }
        // A path or compound path paints along its outline, and inside it where it has a visible
        // fill: a point along the outline, or (filled) a point of a 9 × 9 grid over the part of the
        // box inside a region's bounds that lies in both its fill and the region, must show.
        let filled = has_fill(n);
        let outline: Option<(Vec<&craft_geom::PathData>, craft_geom::FillRule)> = match &n.kind {
            NodeKind::Path { path, rule, .. } => Some((vec![path], *rule)),
            NodeKind::Compound { children, rule } => Some((children.iter().filter(|c| c.visible).filter_map(|c| c.path_data()).collect(), *rule)),
            _ => None,
        };
        if let Some((paths, own_rule)) = outline {
            use craft_geom::ParamCurve;
            use craft_geom::kurbo::ParamCurveArclen;
            let half = stroke_reach(n);
            let in_region = |p: Point| {
                if !self.charge_clip_work(cost) {
                    return false;
                }
                regions.iter().any(|(bp, rule)| {
                    craft_geom::hit::fill_contains(bp, *rule, p) || half > 0.0 && craft_geom::hit::stroke_contains(bp, 0.0, half, p)
                })
            };
            let mut fill = craft_geom::BezPath::new();
            for p in &paths {
                fill.extend(p.to_bezpath().elements().iter().copied());
            }
            // At most 4,096 points along the outline, shared among its segments by length, no
            // farther apart than half the smallest region's width or height where that allows.
            let step = regions
                .iter()
                .map(|(bp, _)| bp.bounding_box())
                .chain(area)
                .map(|rb| rb.width().min(rb.height()))
                .fold(f64::INFINITY, f64::min)
                .max(0.01)
                / 2.0;
            // With a marquee, only the outline inside it (within the stroke's reach) counts.
            let picked = area.map(|r| r.inflate(half, half));
            let segs: Vec<(craft_geom::PathSeg, f64)> = fill
                .segments()
                .take(4096)
                .map(|s| {
                    let len = s.arclen(0.5);
                    (s, if len.is_finite() { len } else { 0.0 })
                })
                .collect();
            let total: f64 = segs.iter().map(|(_, l)| l).sum();
            let points = (total / step).ceil().clamp(64.0, 4096.0);
            let along = segs.iter().any(|(seg, len)| {
                let n = if total > 0.0 { (points * len / total).round().clamp(1.0, 4096.0) as u32 } else { 1 };
                (0..=n).any(|i| {
                    let p = seg.eval(f64::from(i) / f64::from(n));
                    picked.is_none_or(|r| r.contains(p)) && in_region(p)
                })
            });
            return along
                || filled
                    && regions.iter().any(|(bp, _)| {
                        let g = b.intersect(bp.bounding_box());
                        valid(&g)
                            && (0..81).any(|i| {
                                let p = Point::new(g.x0 + g.width() * f64::from(i % 9) / 8.0, g.y0 + g.height() * f64::from(i / 9) / 8.0);
                                in_region(p) && craft_geom::hit::fill_contains(&fill, own_rule, p)
                            })
                    });
        }
        // The bounded box/region precheck above is sufficient for non-path artwork.
        true
    }

    /// Does the marquee `r` touch what `n` paints? A path or a compound path is touched where its
    /// outline comes within half its widest visible stroke of `r` or, when it has a visible fill,
    /// where `r`'s centre lies in that fill; any other object is touched by its box.
    fn touches(&self, n: &Node, r: Rect) -> bool {
        let boxed = n.visual_bounds_with(&self.boxes).is_some_and(|b| b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1);
        let filled = || has_fill(n);
        let half = stroke_reach(n);
        let near = r.inflate(half, half);
        let crosses = |paths: &[&craft_geom::PathData], rule: craft_geom::FillRule| {
            paths.iter().any(|p| craft_geom::hit::intersects_rect(p, near))
                || filled() && {
                    let mut bp = craft_geom::BezPath::new();
                    for p in paths {
                        bp.extend(p.to_bezpath().elements().iter().copied());
                    }
                    // A point on a 5 × 5 grid over the part of the marquee in the path's box lies
                    // in its fill.
                    use craft_geom::kurbo::Shape;
                    let g = r.intersect(bp.bounding_box());
                    g.width() >= 0.0
                        && g.height() >= 0.0
                        && (0..25).any(|i| {
                            let p = Point::new(g.x0 + g.width() * f64::from(i % 5) / 4.0, g.y0 + g.height() * f64::from(i / 5) / 4.0);
                            craft_geom::hit::fill_contains(&bp, rule, p)
                        })
                }
        };
        match &n.kind {
            NodeKind::Path { path, rule, .. } => boxed && crosses(&[path], *rule),
            NodeKind::Compound { children, rule } => {
                let paths: Vec<&craft_geom::PathData> = children.iter().filter(|c| c.visible).filter_map(|c| c.path_data()).collect();
                boxed && crosses(&paths, *rule)
            }
            _ => boxed,
        }
    }
}

/// The regions where opacity mask art `art` lets the masked object show: the regions
/// ([`vectorcraft_doc::hit::clip_regions`]) of its visible paths and compound paths filled lighter
/// than black (a solid color, a gradient with a stop lighter than black, or a pattern), the
/// outlines of the strokes lighter than black they have (dashes read as solid), the frames of its
/// images, the boxes of its type painted lighter than black, the boxes of art with effects (with
/// what the effects reach), and the regions of its clip groups and live objects whole. Black,
/// unfilled and unstroked paths without effects hide; how light the art is beyond that is not
/// read. Strokes are outlined along at most `budget` segments in all (it counts down); past that
/// a stroke counts by its box grown by half its width.
fn mask_regions(art: &Node, budget: &mut usize) -> Vec<Region> {
    // Any color but black lets the masked art show.
    fn light(p: &Paint) -> bool {
        let lit = |c: &Color| c.to_rgba8(1.0)[..3].iter().any(|v| *v > 0);
        match p {
            Paint::None => false,
            Paint::Solid { color, .. } => lit(color),
            Paint::Gradient(g) => g.gradient.stops.iter().any(|s| lit(&s.color)),
            _ => true,
        }
    }
    fn walk(n: &Node, depth: usize, out: &mut Vec<Region>, budget: &mut usize) {
        use craft_geom::kurbo::Shape;
        // The mask art's root masks even when it is hidden.
        // Guides draw nothing.
        if depth > MAX_THEME_DEPTH || depth > 0 && (!n.visible || n.opacity <= 0.0) || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
            return;
        }
        // Art with effects can show light anywhere near it (a glow on black art): it counts
        // whole, as a clipping path would.
        let effects = !n.appearance.effects.is_empty()
            || n.appearance.items.iter().any(|it| match it {
                vectorcraft_doc::AppearanceItem::Fill(l) => l.visible && !l.effects.is_empty(),
                vectorcraft_doc::AppearanceItem::Stroke(l) => l.visible && !l.effects.is_empty(),
            });
        if effects {
            if let Some(b) = n.visual_bounds() {
                out.push((b.to_path(0.1), craft_geom::FillRule::NonZero));
            }
            return;
        }
        let lit = n
            .appearance
            .items
            .iter()
            .any(|it| matches!(it, vectorcraft_doc::AppearanceItem::Fill(l) if l.visible && l.opacity > 0.0 && light(&l.paint)));
        let stroke = n
            .appearance
            .items
            .iter()
            .filter_map(|it| match it {
                vectorcraft_doc::AppearanceItem::Stroke(l) if l.visible && l.opacity > 0.0 && l.width > 0.0 && light(&l.paint) => Some(l.width / 2.0),
                _ => None,
            })
            .fold(None, |a: Option<f64>, w| Some(a.map_or(w, |a| a.max(w))));
        let boxed = |out: &mut Vec<Region>| {
            if let Some(b) = n.geometric_bounds() {
                out.push((b.to_path(0.1), craft_geom::FillRule::NonZero));
            }
        };
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                if lit {
                    out.extend(vectorcraft_doc::hit::clip_regions(n));
                }
                // A stroke shows the art along it: its outline with round ends and corners, a
                // dashed stroke read as solid (the most it can show).
                if let Some(half) = stroke {
                    let paths: Vec<&craft_geom::PathData> = match &n.kind {
                        NodeKind::Path { path, .. } => vec![path],
                        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).collect(),
                        _ => vec![],
                    };
                    for p in paths {
                        // Past MASK_OUTLINE_SEGMENTS outlined segments, a stroke counts by its
                        // box grown by half its width.
                        let segments = p.to_bezpath().elements().len();
                        if *budget < segments {
                            if let Some(b) = p.bounds().filter(|_| half.is_finite()) {
                                out.push((b.inflate(half, half).to_path(0.1), craft_geom::FillRule::NonZero));
                            }
                            continue;
                        }
                        *budget -= segments;
                        let region = craft_pathops::outline_stroke(p, half * 2.0, craft_pathops::Cap::Round, craft_pathops::Join::Round, 10.0);
                        if !region.subpaths.is_empty() {
                            out.push((region.to_bezpath(), craft_geom::FillRule::NonZero));
                        }
                    }
                }
            }
            NodeKind::Image(_) => out.extend(vectorcraft_doc::hit::clip_regions(n)),
            NodeKind::Text(t) => {
                if lit || stroke.is_some() || t.runs.iter().any(|r| light(&r.style.fill) || r.style.stroke_width > 0.0 && light(&r.style.stroke)) {
                    boxed(out);
                }
            }
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
                // A Shaper Group's original shapes are kept but not drawn.
                for (i, c) in n.children().into_iter().flatten().enumerate() {
                    if !vectorcraft_doc::hit::shaper_hides(n, i, None) {
                        walk(c, depth + 1, out, budget);
                    }
                }
            }
            // Clip groups, live objects and placed documents count by the regions they clip to.
            _ => out.extend(vectorcraft_render::effects::clip_outline(n)),
        }
    }
    let mut out = vec![];
    walk(art, 0, &mut out, budget);
    out
}

/// `d` with the template layers that are the whole art of a symbol or of an opacity mask as plain
/// layers: the view draws them while it hides template layers too, without the ones inside them.
fn with_template_roots_shown(d: &Document) -> Cow<'_, Document> {
    fn show(root: &mut std::sync::Arc<Node>) {
        if let NodeKind::Layer { template, .. } = &mut std::sync::Arc::make_mut(root).kind {
            *template = false;
        }
    }
    let masked = |n: &Node| n.extras().mask.as_deref().is_some_and(|m| m.art.is_template());
    if !d.symbols.iter().any(|s| s.art.is_template()) && !d.any_node(masked) {
        return Cow::Borrowed(d);
    }
    let mut shown = d.clone();
    for symbol in shown.symbols.iter_mut().filter(|s| s.art.is_template()) {
        show(&mut symbol.art);
    }
    shown.edit_nodes_where(masked, |n| {
        if let Some(mask) = n.extras_mut().mask.as_deref_mut() {
            show(&mut mask.art);
        }
    });
    Cow::Owned(shown)
}

/// `n` as the view draws it while it hides template layers: without those in it, and with the art it
/// draws in place of each blend, envelope or repeat that holds some, since their boxes still place
/// that art. A clipping path keeps them: they add to its region. `None` when `n` holds no template
/// layer, or is a live object whose art would be more than the `left` objects, which it counts down.
fn without_template_layers(d: &Document, n: &Node, left: &mut usize) -> Option<Node> {
    fn holds_template(n: &Node) -> bool {
        n.children().into_iter().flatten().any(|c| c.is_template() || holds_template(c))
    }
    if matches!(n.kind, NodeKind::Compound { .. }) || !holds_template(n) {
        return None;
    }
    let mut art = if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
        let (mut drawn, _) = vectorcraft_render::effects::expanded_live_group_charged(Some(d), n, left)?;
        drawn.appearance.effects.extend(n.appearance.effects.iter().cloned());
        drawn
    } else {
        n.clone()
    };
    let clip_at = art.clipping_path_index();
    if let Some(children) = art.children_mut() {
        for (i, c) in std::mem::take(children).into_iter().enumerate() {
            if clip_at == Some(i) {
                children.push(c);
            } else if !c.is_template() {
                children.push(without_template_layers(d, &c, left).map_or(c, std::sync::Arc::new));
            }
        }
    }
    Some(art)
}

/// `d` with the art of its symbols as [`without_template_layers`] gives it, to measure symbol
/// instances by. The 9-slice guides of a symbol cut the box of all its art, so that art stays.
/// `None` when that changes no symbol.
fn measuring_without_template_layers(d: &Document, left: &mut usize) -> Option<Document> {
    let arts: Vec<Option<Node>> =
        d.symbols.iter().map(|s| if d.symbol_nine_slice(&s.name).is_some() { None } else { without_template_layers(d, &s.art, left) }).collect();
    if arts.iter().all(Option::is_none) {
        return None;
    }
    let mut measured = d.clone();
    measured.keep_inline_sizes_of(d);
    for (symbol, art) in measured.symbols.iter_mut().zip(arts) {
        if let Some(art) = art {
            symbol.art = std::sync::Arc::new(art);
        }
    }
    Some(measured)
}

/// Is `n` a group or layer with a visible effect that draws its members elsewhere than they lie?
fn moves_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && vectorcraft_render::effects::has_geometry(&n.appearance.effects)
}

/// Does `n` paint, the members of a group or layer left aside?
fn paints_itself(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Image(_)
        | NodeKind::Mesh(_)
        | NodeKind::SymbolInstance { .. }
        | NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Repeat(_) => true,
        _ => shown_paints(n).any(|p| !matches!(p, Paint::None)),
    }
}

/// Does `n` or a visible object in it paint?
fn holds_paint(n: &Node) -> bool {
    if !n.visible || n.opacity <= 0.0 || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
        return false;
    }
    // A compound path paints its members.
    paints_itself(n) || !matches!(n.kind, NodeKind::Compound { .. }) && n.children().into_iter().flatten().any(|c| holds_paint(c))
}

/// Does `n` have a fill item that paints: visible, not fully transparent and not None?
fn has_fill(n: &Node) -> bool {
    n.appearance
        .items
        .iter()
        .any(|it| matches!(it, vectorcraft_doc::AppearanceItem::Fill(l) if l.visible && l.opacity > 0.0 && !matches!(l.paint, Paint::None)))
}

/// How far `n`'s widest painting stroke reaches from its path: half its width (0 without one).
fn stroke_reach(n: &Node) -> f64 {
    let paints = |l: &vectorcraft_doc::StrokeLayer| l.visible && l.opacity > 0.0 && !matches!(l.paint, Paint::None) && l.width.is_finite();
    n.appearance
        .items
        .iter()
        .filter_map(|it| match it {
            vectorcraft_doc::AppearanceItem::Stroke(l) if paints(l) => Some(l.width.max(0.0) / 2.0),
            _ => None,
        })
        .fold(0.0, f64::max)
}

/// The paints `m` shows: its visible fill items and its visible strokes wider than 0, its text's
/// fills and strokes wider than 0, and its colorize paint.
fn shown_paints(m: &Node) -> impl Iterator<Item = &Paint> {
    let runs = match &m.kind {
        NodeKind::Text(t) => t.runs.as_slice(),
        _ => &[],
    };
    let items = m.appearance.items.iter().filter_map(|it| match it {
        vectorcraft_doc::AppearanceItem::Fill(l) if l.visible && l.opacity > 0.0 => Some(&l.paint),
        vectorcraft_doc::AppearanceItem::Stroke(l) if l.visible && l.opacity > 0.0 && l.width > 0.0 => Some(&l.paint),
        _ => None,
    });
    let text = runs.iter().flat_map(|r| std::iter::once(&r.style.fill).chain((r.style.stroke_width > 0.0).then_some(&r.style.stroke)));
    items.chain(text).chain(m.extras().colorize.as_deref())
}

/// Add the colours `m` shows itself to `out` (solid colours, gradient stops, its text's colours
/// and its mesh points; the paints a dynamic symbol instance keeps for objects of its art only
/// when `overrides` is set), and the names of the patterns it paints with to `patterns`, leaving
/// out names already there.
fn paint_colors_of(m: &Node, overrides: bool, out: &mut Vec<Color>, patterns: &mut Vec<String>) {
    let kept = override_paints(m).filter(|_| overrides);
    for p in shown_paints(m).chain(kept) {
        match p {
            Paint::Solid { color, .. } => out.push(*color),
            Paint::Gradient(g) => out.extend(g.gradient.stops.iter().map(|s| s.color)),
            Paint::Pattern { pattern, .. } if !patterns.contains(pattern) => patterns.push(pattern.clone()),
            _ => {}
        }
    }
    if let NodeKind::Mesh(mesh) = &m.kind {
        out.extend(mesh.points.iter().map(|p| p.color));
    }
}

impl<'a> Theme<'a> {
    /// Queue image read `r`, within the limits of a pick: at most [`MAX_THEME_READS`] reads of
    /// [`MAX_THEME_IMAGES`] images; nothing inside clip groups that show nothing.
    fn queue_image(&mut self, r: ImageRead<'a>) {
        if self.images.len() >= MAX_THEME_READS || r.clip.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let key: *const vectorcraft_doc::ImageBlob = r.blob;
        if !self.blobs.contains(&key) {
            if self.blobs.len() >= MAX_THEME_IMAGES {
                return;
            }
            self.blobs.insert(key);
        }
        self.images.push(r);
    }

    /// The colours `m` paints itself ([`paint_colors_of`]; a dynamic symbol instance's paints for
    /// objects of its art only with `overrides`), and the colours its pattern tiles show, read as
    /// document art is read (clip groups and symbols included; the tiles' images join this pick's
    /// image reads). Each pattern's colours
    /// are read once; a pattern whose tile uses itself, directly or through other patterns, adds
    /// nothing more the second time. `depth` is `m`'s ([`Self::read`]): the tiles' art is read one
    /// deeper, and a pattern whose tiles [`MAX_THEME_DEPTH`] cut short is read again when it is
    /// used less deep.
    fn own(&mut self, m: &Node, overrides: bool, depth: usize) -> Vec<Color> {
        let mut out = vec![];
        let mut patterns: Vec<String> = vec![];
        paint_colors_of(m, overrides, &mut out, &mut patterns);
        for name in patterns {
            if let Some((colors, reads, cut)) = self.pattern_colors.get(&name).filter(|e| e.2.is_none_or(|at| depth >= at)) {
                self.cut |= cut.is_some();
                out.extend(colors);
                // The tiles' images count again for each use, within the pick's limits.
                let reads = reads.clone();
                for r in reads {
                    self.queue_image(r);
                }
                continue;
            }
            if self.pattern_stack.contains(&name) || self.pattern_stack.len() >= MAX_THEME_DEPTH {
                continue;
            }
            let Some(def) = self.d.pattern(&name) else { continue };
            let mut sub = Theme::new(self.d).measuring_by(self.measured);
            sub.hide_templates = self.hide_templates;
            sub.template_nodes = self.template_nodes;
            sub.pattern_stack = std::mem::take(&mut self.pattern_stack);
            sub.pattern_stack.push(name.clone());
            sub.pattern_colors = std::mem::take(&mut self.pattern_colors);
            // The tiles' images join this pick's image reads, within its limits.
            sub.images = std::mem::take(&mut self.images);
            sub.blobs = std::mem::take(&mut self.blobs);
            // The tiles share this pick's limits on work too.
            sub.work.set(self.work.get());
            sub.symbol_nodes = self.symbol_nodes;
            sub.mask_budget = self.mask_budget;
            let before = sub.images.len();
            for a in &def.art {
                sub.read(a, None, depth + 1);
            }
            sub.pattern_stack.pop();
            self.pattern_stack = std::mem::take(&mut sub.pattern_stack);
            self.pattern_colors = std::mem::take(&mut sub.pattern_colors);
            let reads: Vec<ImageRead<'a>> = sub.images.get(before..).unwrap_or_default().to_vec();
            self.images = std::mem::take(&mut sub.images);
            self.blobs = std::mem::take(&mut sub.blobs);
            self.work.set(sub.work.get());
            self.clip_work_limited.set(self.clip_work_limited.get() || sub.clip_work_limited.get());
            self.symbol_nodes = sub.symbol_nodes;
            self.mask_budget = sub.mask_budget;
            self.template_nodes = sub.template_nodes;
            self.cut |= sub.cut;
            let colors: Vec<Color> = sub.samples.iter().map(|(c, _)| *c).collect();
            out.extend(&colors);
            self.pattern_colors.insert(name, (colors, reads, sub.cut.then_some(depth)));
        }
        out
    }
}

fn pick_theme(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "recolor.pickTheme";
    let picks = match p.get("picks") {
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= MAX_PICKS => a.iter().map(|v| Pick::param(v, C)).collect::<Result<Vec<_>>>()?,
        Some(Value::Array(a)) => return Err(bad(C, format!("`picks` must hold 1 to {MAX_PICKS} picks (got {})", a.len()))),
        Some(v) => return Err(bad(C, format!("`picks` must be an array (got {v})"))),
        None => return Err(bad(C, "missing `picks`")),
    };
    let n = super::menucmds::whole_or(p, "colors", 5, C)?;
    if !(1..=MAX_THEME_COLORS).contains(&n) {
        return Err(bad(C, format!("`colors` must be between 1 and {MAX_THEME_COLORS} (got {n})")));
    }
    let hide_templates = switch_or(p, "hideTemplates", false, C)?;
    let st = s.doc()?;
    // Without the hidden template layers, in mask art, pattern tiles and symbols too. The emptied
    // layers keep the boxes that place other art, such as the box 9-slice guides cut.
    let rooted = if hide_templates { with_template_roots_shown(&st.doc) } else { Cow::Borrowed(&*st.doc) };
    let shown = if hide_templates { rooted.without_template_layers_for_output() } else { Cow::Borrowed(&*rooted) };
    let d = &*shown;
    // Art isolated inside a hidden template layer does not show, and nothing else can be picked.
    let template = |id: &NodeId| st.doc.node(*id).is_some_and(Node::is_template);
    let isolated_in_hidden = hide_templates && st.isolation.and_then(|iso| st.doc.ancestry(iso)).is_some_and(|a| a.iter().any(template));
    let picks = if isolated_in_hidden { vec![] } else { picks };
    let mut template_nodes = vectorcraft_doc::live::MAX_GENERATED;
    let measured = if hide_templates { measuring_without_template_layers(d, &mut template_nodes) } else { None };
    let mut theme = Theme::new(d).measuring_by(measured.as_ref().unwrap_or(d));
    theme.scope = st.isolation;
    theme.hide_templates = hide_templates;
    theme.template_nodes = template_nodes;
    // In isolation mode: the isolated object, everything inside it and the containers around it.
    let scope: Option<std::collections::HashSet<NodeId>> = st.isolation.and_then(|iso| d.node(iso)).map(|iso| {
        let mut allowed = std::collections::HashSet::new();
        iso.walk(&mut |m| {
            allowed.insert(m.id);
        });
        let mut up = d.parent_of(iso.id);
        while let Some(p) = up {
            allowed.insert(p);
            up = d.parent_of(p);
        }
        allowed
    });
    for pick in picks {
        match pick {
            Pick::At(pt) => {
                // In isolation mode only the isolated art (and the groups around it) can be hit;
                // isolated Shaper Group originals are hittable then.
                let opt = vectorcraft_doc::hit::HitOptions { scope: st.isolation, hide_templates, ..Default::default() };
                let hit = match &scope {
                    Some(allowed) => vectorcraft_doc::hit::hit_test_visible_skipping(d, pt, opt, &|id| !allowed.contains(&id)),
                    None => vectorcraft_doc::hit::hit_test_visible(d, pt, opt),
                };
                if let Some(n) = hit.and_then(|h| d.node(h.top_object(st.isolation))) {
                    theme.read(n, None, 0);
                }
            }
            Pick::Area(r) => match st.isolation.and_then(|iso| d.node(iso)) {
                // In isolation mode a marquee reads the isolated art alone.
                Some(iso) => theme.read(iso, Some(r), 0),
                None => {
                    for l in &d.layers {
                        theme.read(l, Some(r), 0);
                    }
                }
            },
        }
    }
    theme.read_images();
    let colors = vectorcraft_color::recolor::theme_palette(&theme.samples, index(n));
    Ok(json!({"colors": colors.iter().map(key_str).collect::<Vec<_>>(), "objects": theme.objects, "clipWorkLimited": theme.clip_work_limited.get()}))
}

/// A color the art uses: how often, and the global swatch of its first linked use in paint order.
struct Used {
    color: Color,
    count: usize,
    swatch: Option<String>,
    /// The global swatch of the first linked use that is not a gradient stop mixing the swatch's
    /// ink with process inks, with the tint (0..1) its paint stores when the paint gives one.
    plain: Option<(String, Option<f32>)>,
}

/// The unique colours of the objects `ids` and the objects inside them, most used first (ties by
/// key): fills, strokes, gradient stops, text, mesh points, the tiles of the patterns used as
/// fills or strokes, and the tiles of the patterns those tiles use. With `only`, an object not in it is left out with everything it holds.
fn used_colors(d: &Document, ids: &[NodeId], only: Option<&BTreeSet<NodeId>>) -> Vec<Used> {
    fn read<'a>(n: &'a Node, only: Option<&BTreeSet<NodeId>>, out: &mut Vec<&'a Node>) {
        if only.is_some_and(|o| !o.contains(&n.id)) {
            return;
        }
        out.push(n);
        for c in n.children().into_iter().flatten() {
            read(c, only, out);
        }
    }
    let mut index: HashMap<ColorKey, usize> = HashMap::new();
    let mut used: Vec<(ColorKey, Used)> = vec![];
    let mut count_tint = |c: &Color, link: Option<&str>, tint: Option<f32>, mixed: bool| {
        let k = ColorKey::of(c);
        let i = *index.entry(k).or_insert_with(|| {
            used.push((k, Used { color: *c, count: 0, swatch: None, plain: None }));
            used.len() - 1
        });
        let u = &mut used[i].1;
        u.count += 1;
        if u.swatch.is_some() && (u.plain.is_some() || mixed) {
            return;
        }
        if let Some(l) = link.filter(|l| d.swatch(l).is_some_and(|w| w.global && w.paint.color().is_some())) {
            if u.swatch.is_none() {
                u.swatch = Some(l.to_string());
            }
            if u.plain.is_none() && !mixed {
                u.plain = Some((l.to_string(), tint));
            }
        }
    };
    // The patterns used as fills or strokes, and the patterns their tiles use: each tile counts
    // once, and a pattern whose tile uses itself, directly or through other patterns, counts once.
    let mut patterns: Vec<&str> = vec![];
    let mut nodes = vec![];
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        read(n, only, &mut nodes);
    }
    for m in nodes {
        paints(m, &mut count_tint, &mut patterns);
    }
    let mut next = 0;
    while let Some(&name) = patterns.get(next) {
        next += 1;
        for a in d.pattern(name).map(|def| def.art.as_slice()).unwrap_or_default() {
            a.walk(&mut |m| paints(m, &mut count_tint, &mut patterns));
        }
    }
    used.sort_by(|a, b| b.1.count.cmp(&a.1.count).then(a.0.cmp(&b.0)));
    used.into_iter().map(|(_, u)| u).collect()
}

#[cfg(test)]
thread_local! {
    /// Tests: how many objects [`several_colors`] read on this thread.
    static SEVERAL_COLORS_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether [`used_colors`] lists more than one color for the objects `ids`. The objects are read
/// until a second color turns up.
fn several_colors(d: &Document, ids: &[NodeId], only: Option<&BTreeSet<NodeId>>) -> bool {
    struct Seen<'a> {
        first: Option<ColorKey>,
        several: bool,
        patterns: Vec<&'a str>,
    }
    impl<'a> Seen<'a> {
        fn read(&mut self, m: &'a Node) {
            #[cfg(test)]
            SEVERAL_COLORS_READS.with(|c| c.set(c.get() + 1));
            let (first, several) = (&mut self.first, &mut self.several);
            paints(
                m,
                &mut |c, _, _, _| {
                    let k = ColorKey::of(c);
                    match first {
                        None => *first = Some(k),
                        Some(f) => *several |= *f != k,
                    }
                },
                &mut self.patterns,
            );
        }
        fn read_tree(&mut self, n: &'a Node, only: Option<&BTreeSet<NodeId>>) {
            if self.several || only.is_some_and(|o| !o.contains(&n.id)) {
                return;
            }
            self.read(n);
            for c in n.children().into_iter().flatten() {
                self.read_tree(c, only);
                if self.several {
                    return;
                }
            }
        }
    }
    let mut seen = Seen { first: None, several: false, patterns: vec![] };
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        seen.read_tree(n, only);
        if seen.several {
            return true;
        }
    }
    let mut next = 0;
    while !seen.several
        && let Some(&name) = seen.patterns.get(next)
    {
        next += 1;
        for a in d.pattern(name).map(|def| def.art.as_slice()).unwrap_or_default() {
            let _ = a.try_walk(&mut |m| {
                seen.read(m);
                if seen.several { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
            });
            if seen.several {
                break;
            }
        }
    }
    seen.several
}

impl Session {
    /// Whether the objects `recolor.colors` reads without `ids` use more than one color: the
    /// selection, or with nothing selected the objects Select All takes. False without a document.
    pub fn several_colors_used(&self) -> bool {
        let Ok((ids, only)) = scope_ids(self, &Value::Null, "recolor.colors") else { return false };
        self.doc().is_ok_and(|st| several_colors(&st.doc, &ids, only.as_ref()))
    }
}

/// Count the colors `m` holds itself with `count` (the color, its swatch, the tint the paint
/// stores, and whether it is a gradient stop that mixes the swatch's ink with process inks), and
/// add the patterns it is painted with to `patterns`.
fn paints<'a>(m: &'a Node, count: &mut impl FnMut(&Color, Option<&str>, Option<f32>, bool), patterns: &mut Vec<&'a str>) {
    for p in node_paints(m).chain(override_paints(m)) {
        match p {
            Paint::Solid { color, swatch, tint } => count(color, swatch.as_deref(), Some(*tint), false),
            Paint::Gradient(g) => g.gradient.stops.iter().for_each(|s| count(&s.color, s.swatch.as_deref(), Some(s.tint), s.plates.is_some())),
            Paint::Pattern { pattern, .. } if !patterns.contains(&pattern.as_str()) => patterns.push(pattern),
            _ => {}
        }
    }
    if let NodeKind::Mesh(mesh) = &m.kind {
        mesh.points.iter().for_each(|p| count(&p.color, p.swatch.as_deref(), p.swatch.is_some().then_some(p.tint), false));
    }
}

/// The colors `n` shows, in paint order ([`node_colors`]), then the colors of the tiles of the
/// patterns it uses as fills or strokes, and of the patterns those tiles use (each pattern once).
fn shown_colors<'a>(d: &'a Document, n: &'a Node) -> Vec<Color> {
    let mut colors = vec![];
    node_colors(n, &mut |c, _| colors.push(*c));
    let mut patterns: Vec<&str> = vec![];
    pattern_names(n, &mut patterns);
    let mut next = 0;
    while let Some(&name) = patterns.get(next) {
        next += 1;
        for a in d.pattern(name).map(|def| def.art.as_slice()).unwrap_or_default() {
            node_colors(a, &mut |c, _| colors.push(*c));
            pattern_names(a, &mut patterns);
        }
    }
    colors
}

/// Adds the names of the patterns `n` and the objects inside it use as fills or strokes to `names`,
/// leaving out names already there.
fn pattern_names<'a>(n: &'a Node, names: &mut Vec<&'a str>) {
    n.walk(&mut |m| {
        for p in node_paints(m) {
            if let Paint::Pattern { pattern, .. } = p
                && !names.contains(&pattern.as_str())
            {
                names.push(pattern);
            }
        }
    });
}

/// The objects whose colors `recolor.colors` and `recolor.reduce` read, for [`used_colors`]: `ids`
/// (each checked) or else the selection, with everything they hold; with nothing selected, the
/// objects Select All takes and the objects inside them, leaving out every hidden or locked object
/// with what it holds and the objects of hidden, locked and template layers (the second value
/// lists the objects read). Objects listed twice or inside another one listed are dropped, so
/// their colors count once.
fn scope_ids(s: &Session, p: &Value, cmd: &str) -> Result<(Vec<NodeId>, Option<BTreeSet<NodeId>>)> {
    let st = s.doc()?;
    let ids = match p.get("ids") {
        Some(_) => checked_ids_param(s, p, "ids", cmd)?,
        None if st.selection.is_empty() => return Ok(all_art(st)),
        None => st.selection.objects.clone(),
    };
    let mut seen = BTreeSet::new();
    Ok((super::edit::outermost(&st.doc, ids).into_iter().filter(|id| seen.insert(*id)).collect(), None))
}

/// The objects Select All takes, and the objects whose colors count ([`scope_ids`] with nothing
/// selected).
fn all_art(st: &crate::DocState) -> (Vec<NodeId>, Option<BTreeSet<NodeId>>) {
    let only = super::select::selectable_ids(&st.doc, st.isolation);
    (super::select::selectable(&st.doc, st.isolation), Some(only))
}

/// The `colors` list of `recolor.colors` and `color.used` for the objects `ids` (see
/// [`used_colors`]). Each names the swatch of its first linked use. With `with_color`, each has its
/// color in its own model, and the swatch and tint come from its first linked use that is not a
/// gradient stop mixing the swatch's ink with process inks (none when every linked use is one).
fn colors_json(used: &[Used], with_color: bool) -> Vec<Value> {
    used.iter()
        .map(|u| {
            let mut v = json!({"key": key_str(&u.color), "hex": u.color.to_hex(), "count": u.count});
            if with_color {
                v["color"] = json!(u.color);
                if let Some((w, tint)) = &u.plain {
                    v["swatch"] = json!(w);
                    if let Some(t) = tint {
                        v["tint"] = json!((f64::from(*t) * 100_000.0).round() / 1000.0);
                    }
                }
            } else if let Some(w) = &u.swatch {
                v["swatch"] = json!(w);
            }
            v
        })
        .collect()
}

fn colors(s: &mut Session, p: &Value) -> Result<Value> {
    let (ids, only) = scope_ids(s, p, "recolor.colors")?;
    let st = s.doc()?;
    Ok(json!({ "colors": colors_json(&used_colors(&st.doc, &ids, only.as_ref()), false) }))
}

/// `color.used {selection?, limit?}`: the colors of the selection, or of the art Select All takes.
fn used(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.used";
    let limit = super::index_opt(p, "limit", C)?.unwrap_or(usize::MAX);
    let selection = switch_or(p, "selection", true, C)? && !s.doc()?.selection.is_empty();
    let (ids, only) = if selection { scope_ids(s, &json!({}), C)? } else { all_art(s.doc()?) };
    let st = s.doc()?;
    let used = used_colors(&st.doc, &ids, only.as_ref());
    let uses: usize = used.iter().map(|u| u.count).sum();
    let shown = used.get(..limit.min(used.len())).unwrap_or_default();
    Ok(json!({ "colors": colors_json(shown, true), "selection": selection, "uses": uses }))
}

/// `recolor.weigh`'s rows as given, each with `from` as a list (a `{current: new}` map gives a
/// row per entry). The rows have already been read by [`parse_rows`].
fn given_rows(p: &Value) -> Vec<Value> {
    match p.get("map") {
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|r| {
                let mut r = r.clone();
                if let Some(f) = r.get("from").filter(|f| !f.is_array()).cloned() {
                    r["from"] = json!([f]);
                }
                r
            })
            .collect(),
        Some(Value::Object(m)) => m.iter().map(|(k, v)| json!({"from": [k], "to": v})).collect(),
        _ => vec![],
    }
}

fn weigh(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "recolor.weigh";
    let rows = parse_rows(p, C)?;
    let weights = match crate::cmd::given(p, "weights") {
        None => None,
        Some(Value::Array(a)) if a.len() == rows.len() => Some(
            a.iter()
                .map(|v| {
                    v.as_f64()
                        .filter(|x| x.is_finite() && *x >= 0.0)
                        .ok_or_else(|| bad(C, format!("each weight must be a number of 0 or more (got {v})")))
                })
                .collect::<Result<Vec<f64>>>()?,
        ),
        Some(v) => return Err(bad(C, format!("`weights` must be a list of {} numbers, one per row (got {v})", rows.len()))),
    };
    let active: Vec<usize> = (0..rows.len()).filter(|&i| !rows[i].exclude).collect();
    if let Some(w) = &weights
        && !active.is_empty()
        && !active.iter().any(|&i| w[i] > 0.0)
    {
        return Err(bad(C, "at least one row that isn't excluded needs a weight above 0"));
    }
    let (ids, only) = scope_ids(s, p, C)?;
    let st = s.doc()?;
    let mut used: Vec<Option<Used>> = used_colors(&st.doc, &ids, only.as_ref()).into_iter().map(Some).collect();
    let mut by_key: HashMap<ColorKey, usize> = HashMap::new();
    let mut by_hex: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, u) in used.iter().enumerate().filter_map(|(i, u)| Some((i, u.as_ref()?))) {
        by_key.insert(ColorKey::of(&u.color), i);
        by_hex.entry(u.color.to_hex()).or_default().push(i);
    }
    // Each current colour's uses and global swatch. A use counts where recolor.apply recolors it:
    // rows with a new colour first, exact colours before hex colours, the first row that lists it;
    // then the other rows that aren't excluded, in the same way. `owner` holds the row and entry that took each colour,
    // and `shadows` the entries of rows with a new colour whose colours other entries took.
    let mut owner: Vec<Option<(usize, usize)>> = vec![None; used.len()];
    let mut shadows: Vec<(usize, usize, Vec<usize>)> = vec![];
    let mut found: Vec<Vec<(usize, Option<String>)>> = rows.iter().map(|r| vec![(0, None); r.from.len()]).collect();
    for recolors in [true, false] {
        for hex in [false, true] {
            for (r, row) in rows.iter().enumerate().filter(|(_, r)| !r.exclude && r.new_color().is_some() == recolors) {
                for (e, m) in row.from.iter().enumerate().filter(|(_, m)| matches!(m, Match::Hex(_)) == hex) {
                    let hits: Vec<usize> = match m {
                        Match::Key(k) => by_key.get(k).copied().into_iter().collect(),
                        Match::Hex(h) => by_hex.get(h).cloned().unwrap_or_default(),
                    };
                    let (mut uses, mut link, mut took, mut taken) = (0, None, false, vec![]);
                    for i in hits {
                        match used[i].take() {
                            Some(u) => {
                                uses += u.count;
                                link = link.or(u.swatch);
                                took = true;
                                owner[i] = Some((r, e));
                            }
                            None => taken.push(i),
                        }
                    }
                    found[r][e] = (uses, link);
                    if recolors && !took && !taken.is_empty() {
                        shadows.push((r, e, taken));
                    }
                }
            }
        }
    }
    // The units that move: in each row that isn't excluded, the colours linked to one global
    // swatch go together, each other colour on its own, and the unit of the first colour stays.
    let (mut units, mut members): (Vec<WeighUnit>, Vec<(usize, Vec<usize>)>) = (vec![], vec![]);
    let mut unit_of: HashMap<(usize, usize), usize> = HashMap::new();
    for (n, &r) in active.iter().enumerate() {
        let mut groups: Vec<(Option<&String>, Vec<usize>, usize)> = vec![];
        let mut by_link: HashMap<&String, usize> = HashMap::new();
        for (e, (uses, link)) in found[r].iter().enumerate() {
            let g = match link {
                Some(l) => *by_link.entry(l).or_insert_with(|| {
                    groups.push((Some(l), vec![], 0));
                    groups.len() - 1
                }),
                None => {
                    groups.push((None, vec![], 0));
                    groups.len() - 1
                }
            };
            groups[g].1.push(e);
            groups[g].2 += uses;
        }
        for (k, (_, entries, uses)) in groups.into_iter().enumerate() {
            for &e in &entries {
                unit_of.insert((r, e), units.len());
            }
            units.push(WeighUnit { color: rows[r].from[entries[0]].color(), uses: uses as f64, row: n, fixed: k == 0 });
            members.push((r, entries));
        }
    }
    // recolor.apply matches a colour to the first row with a new colour that lists it. A colour
    // that another such row's first colour also lists stays where it is; another row's other
    // entries for a colour that moves are dropped from that row below.
    let owners = |taken: &[usize]| -> Vec<usize> { taken.iter().filter_map(|&i| unit_of.get(&owner[i]?).copied()).collect() };
    for (_, _, taken) in shadows.iter().filter(|(_, e, _)| *e == 0) {
        for u in owners(taken) {
            units[u].fixed = true;
        }
    }
    if let Some(w) = &weights {
        // Only rows with a new colour recolor what they hold, so only they give and take colours.
        let movers: Vec<usize> = (0..active.len()).filter(|&n| rows[active[n]].new_color().is_some()).collect();
        let anchors: Vec<Color> =
            movers.iter().map(|&n| rows[active[n]].from.first().map(Match::color).or(rows[active[n]].to).unwrap_or_default()).collect();
        let mut mover_of = vec![None; active.len()];
        for (m, &n) in movers.iter().enumerate() {
            mover_of[n] = Some(m);
        }
        let at: Vec<Option<usize>> = units.iter().map(|u| mover_of[u.row]).collect();
        let sub: Vec<WeighUnit> = units.iter().zip(&at).filter_map(|(u, m)| Some(WeighUnit { row: (*m)?, ..*u })).collect();
        let to = weigh_rows(&sub, &anchors, &movers.iter().map(|&n| w[active[n]]).collect::<Vec<_>>());
        for ((u, _), m) in units.iter_mut().zip(&at).filter(|(_, m)| m.is_some()).zip(to) {
            u.row = movers[m];
        }
    }
    let mut out = given_rows(p);
    if weights.is_some() {
        // Each row's colours: those that stayed, in their order, then those that came to it.
        // A row's entry for a colour that moved to another row would take it back, so it goes.
        let moved = |u: usize| active[units[u].row] != members[u].0;
        let dropped: std::collections::HashSet<(usize, usize)> =
            shadows.iter().filter(|(_, e, taken)| *e != 0 && owners(taken).into_iter().any(moved)).map(|(r, e, _)| (*r, *e)).collect();
        let old: Vec<Vec<Value>> = out.iter().map(|r| r["from"].as_array().cloned().unwrap_or_default()).collect();
        let mut stayed: Vec<Vec<usize>> = active.iter().map(|_| vec![]).collect();
        let mut came: Vec<Vec<Value>> = active.iter().map(|_| vec![]).collect();
        for (u, (r, entries)) in units.iter().zip(&members) {
            let kept = entries.iter().copied().filter(|&e| !dropped.contains(&(*r, e)));
            if active[u.row] == *r {
                stayed[u.row].extend(kept);
            } else {
                came[u.row].extend(kept.filter_map(|e| old[*r].get(e).cloned()));
            }
        }
        for (n, &r) in active.iter().enumerate() {
            stayed[n].sort_unstable();
            let mut from: Vec<Value> = stayed[n].iter().filter_map(|&e| old[r].get(e).cloned()).collect();
            from.append(&mut came[n]);
            if let Some(row) = out.get_mut(r) {
                row["from"] = Value::Array(from);
            }
        }
    }
    let shares = row_shares(&units, active.len());
    let mut all = vec![0.0; rows.len()];
    for (n, &r) in active.iter().enumerate() {
        all[r] = shares[n];
    }
    Ok(json!({"map": out, "shares": all}))
}

/// The `method` parameter (`default` without one). A `method` that is not a string,
/// such as `5`, names no method.
fn method_param(p: &Value, cmd: &str, default: Method) -> Result<Method> {
    let (m, named) = match crate::cmd::given(p, "method") {
        None => return Ok(default),
        Some(Value::String(m)) => (m.clone(), true),
        Some(v) => (v.to_string(), false),
    };
    Method::parse(&m).filter(|_| named).ok_or_else(|| {
        let ids: Vec<&str> = Method::ALL.iter().map(|m| m.id()).collect();
        bad(cmd, format!("unknown method `{m}` ({})", ids.join("|")))
    })
}

fn key_str(c: &Color) -> Value {
    json!(ColorKey::of(c).to_string())
}

fn reduce(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "recolor.reduce";
    let method = method_param(p, C, Method::ScaleTints)?;
    let palette = super::swatchlib::limit_param(s, p, C)?;
    let def = Preserve::default();
    let given = match crate::cmd::given(p, "preserve") {
        None => &Value::Null,
        Some(v @ Value::Object(_)) => v,
        Some(_) => return Err(bad(C, "`preserve` must be an object")),
    };
    let flag = |k: &str, d: bool| switch_or(given, k, d, C);
    let preserve = Preserve { white: flag("white", def.white)?, black: flag("black", def.black)?, grays: flag("grays", def.grays)? };
    let colors = match crate::cmd::given(p, "colors") {
        None => None,
        Some(_) => Some(index(super::menucmds::whole_or(p, "colors", 0, C)?)),
    };
    let (ids, only) = scope_ids(s, p, C)?;
    let st = s.doc()?;
    let (kept, used): (Vec<Used>, Vec<Used>) = used_colors(&st.doc, &ids, only.as_ref()).into_iter().partition(|u| preserve.keeps(&u.color));
    // Units that stay together: the tints of a global swatch, else one colour each.
    let mut units: Vec<Vec<&Used>> = vec![];
    for u in &used {
        match units.iter_mut().find(|g| u.swatch.is_some() && g[0].swatch == u.swatch) {
            Some(g) => g.push(u),
            None => units.push(vec![u]),
        }
    }
    let unit_colors = |g: &[&Used]| g.iter().map(|u| u.color).collect::<Vec<_>>();
    let rows: Vec<Vec<&Used>> = match colors {
        Some(n) if n < units.len() => {
            let keys: Vec<Color> = units.iter().map(|g| method.key_color(&unit_colors(g)).unwrap_or_default()).collect();
            let weights: Vec<f32> = units.iter().map(|g| g.iter().map(|u| u.count as f32).sum()).collect();
            cluster(&keys, &weights, n).into_iter().map(|ix| ix.into_iter().flat_map(|i| units[i].iter().copied()).collect()).collect()
        }
        _ => units,
    };
    let map: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut from = unit_colors(row);
            let key = method.key_color(&from).unwrap_or_default();
            // The row's colour first.
            if let Some(i) = from.iter().position(|c| *c == key) {
                from[..=i].rotate_right(1);
            }
            let to = palette.as_ref().map_or(key, |pl| pl.nearest(key));
            json!({"from": from.iter().map(key_str).collect::<Vec<_>>(), "to": key_str(&to)})
        })
        .collect();
    Ok(json!({"map": map, "preserved": kept.iter().map(|u| key_str(&u.color)).collect::<Vec<_>>(), "method": method.id()}))
}

/// The `globalAdjust` parameter: `{saturation?, brightness?, temperature?, luminosity?}`, each a
/// percentage from -100 to 100 (0 when left out), as amounts from -1 to 1.
fn adjust_param(p: &Value, cmd: &str) -> Result<GlobalAdjust> {
    let given = match crate::cmd::given(p, "globalAdjust") {
        None => return Ok(GlobalAdjust::default()),
        Some(v @ Value::Object(_)) => v,
        Some(_) => return Err(bad(cmd, "`globalAdjust` must be an object")),
    };
    let amount = |key: &str| -> Result<f32> {
        let x = super::number_or(given, key, 0.0, cmd)?;
        let (min, max) = (-100, 100);
        if !(f64::from(min)..=f64::from(max)).contains(&x) {
            return Err(bad(cmd, format!("`{key}` must be between {min} and {max} (got {x})")));
        }
        Ok((x / 100.0) as f32)
    };
    Ok(GlobalAdjust {
        saturation: amount("saturation")?,
        brightness: amount("brightness")?,
        temperature: amount("temperature")?,
        luminosity: amount("luminosity")?,
    })
}

/// A current colour of a row: an exact colour, or every colour shown as a hex.
enum Match {
    Key(ColorKey),
    Hex(String),
}

impl Match {
    /// A colour key, a hex (`#rrggbb`) or a colour value. `None` for a hex color with an alpha
    /// part (`#rrggbbaa` or `#rgba`).
    fn of(v: &Value) -> Option<Self> {
        if let Some(s) = v.as_str() {
            if let Some(k) = ColorKey::parse(s) {
                return Some(Match::Key(k));
            }
            return Color::from_hex(s).filter(|_| !super::hex_with_alpha(s)).map(|c| Match::Hex(c.to_hex()));
        }
        color_value(v).map(|c| Match::Key(ColorKey::of(&c)))
    }
    fn color(&self) -> Color {
        match self {
            Match::Key(k) => k.color(),
            Match::Hex(h) => Color::from_hex(h).unwrap_or_default(),
        }
    }
    fn to_json(&self) -> Value {
        match self {
            Match::Key(k) => json!(k.to_string()),
            Match::Hex(h) => json!(h),
        }
    }
}

/// A row of the map: its current colours and its new colour; an excluded row keeps its colours.
struct Row {
    from: Vec<Match>,
    to: Option<Color>,
    exclude: bool,
    /// The tint (0..1) of a global or spot swatch the new color is (with `limitTo`): art linked to
    /// the swatch takes this share of the tint the method gives it.
    tint: f32,
    /// The row's own `model`, which takes the place of the command's for its colors.
    model: Option<ModelRule>,
    /// `added`: with no current colors, the new color is a color added to the group, which it
    /// joins after the colors of the rows with current colors.
    added: bool,
    /// `swatch`: the library key ("document" for the document's swatches) and the name of the
    /// swatch the new color was picked from.
    swatch: Option<(String, String)>,
}

/// The color model a row's colors take (`model`): each color's own, the new color's, or the
/// document's.
#[derive(Clone, Copy, PartialEq)]
enum ModelRule {
    Keep,
    New,
    Document,
}

impl ModelRule {
    /// The `model` of `v` (a row or the command's parameters); a given `model` must be a string.
    fn param(v: &Value, cmd: &str) -> Result<Option<Self>> {
        match v.get("model") {
            None => Ok(None),
            Some(Value::String(m)) => match m.as_str() {
                "keep" => Ok(Some(Self::Keep)),
                "new" => Ok(Some(Self::New)),
                "document" => Ok(Some(Self::Document)),
                other => Err(bad(cmd, format!("unknown model `{other}` (keep, new or document)"))),
            },
            Some(other) => Err(bad(cmd, format!("bad model {other} (keep, new or document)"))),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::New => "new",
            Self::Document => "document",
        }
    }
}

impl Row {
    /// The new colour, unless the row is excluded.
    fn new_color(&self) -> Option<Color> {
        self.to.filter(|_| !self.exclude)
    }
}

/// The rows of a `map` parameter, in order: an array of `{from, to, exclude?}` or an object of
/// `current: new` pairs.
fn parse_rows(p: &Value, cmd: &str) -> Result<Vec<Row>> {
    let new = |v: Option<&Value>| -> Result<Option<Color>> {
        match v {
            None | Some(Value::Null) => Ok(None),
            Some(v) => color_value(v).map(Some).ok_or_else(|| bad(cmd, format!("bad new colour {v}"))),
        }
    };
    let cur = |v: &Value| Match::of(v).ok_or_else(|| bad(cmd, format!("bad current colour {v}")));
    match p.get("map") {
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| {
                Ok(Row { from: vec![cur(&json!(k))?], to: new(Some(v))?, exclude: false, tint: 1.0, model: None, added: false, swatch: None })
            })
            .collect(),
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|r| {
                let from = match r.get("from") {
                    Some(Value::Array(a)) => a.iter().map(cur).collect::<Result<Vec<_>>>()?,
                    Some(v) => vec![cur(v)?],
                    None => return Err(bad(cmd, "each row needs `from`")),
                };
                let tint = super::paint::tint_param(r, cmd)?.unwrap_or(1.0);
                let model = ModelRule::param(r, cmd)?;
                let added = switch_or(r, "added", false, cmd)?;
                let swatch = match r.get("swatch") {
                    None | Some(Value::Null) => None,
                    Some(w) => {
                        let name = w.get("name").and_then(Value::as_str).filter(|n| !n.is_empty());
                        let library = match w.get("library") {
                            None | Some(Value::Null) => Some(super::swatchlib::DOCUMENT_SWATCHES),
                            Some(l) => l.as_str().filter(|l| !l.is_empty()),
                        };
                        match (name, library) {
                            (Some(n), Some(l)) => Some((l.to_string(), n.to_string())),
                            _ => return Err(bad(cmd, format!("a row's `swatch` must be {{name, library?}} with a name and a library id: {w}"))),
                        }
                    }
                };
                Ok(Row { from, to: new(r.get("to"))?, exclude: switch_or(r, "exclude", false, cmd)?, tint, model, added, swatch })
            })
            .collect(),
        _ => Err(bad(cmd, "missing `map` (rows [{from, to}] or {current: new})")),
    }
}

/// The document swatch a row's new colour is: its name, whether it is global (art links to it,
/// with tints) and the colour art linked to it shows (a process colour's own colour).
#[derive(Clone)]
struct Link {
    name: String,
    global: bool,
    color: Color,
    /// The row's tint of the swatch (0..1).
    tint: f32,
}

/// A global swatch of the color group `recolor.apply` rewrites: its name, its own color, the color
/// it is rewritten with, the color art linked to it shows afterwards and whether that is another
/// color than before.
struct GroupSwatch {
    name: String,
    own: Color,
    color: Color,
    shown: Color,
    changes: bool,
}

/// The current colors, color keys and hexes together, a map separates one by one also for an image's
/// pixels, at most.
const MAX_SEPARATED: usize = 4096;

/// A parsed map ready to recolour: the row of each current colour, and the swatch of each row's
/// new colour.
struct ColorMap {
    rows: Vec<RowMap>,
    links: Vec<Option<Link>>,
    /// The new color of each of `rows`.
    tos: Vec<Color>,
    /// The global swatches of the color group being rewritten.
    group: Vec<GroupSwatch>,
    keys: HashMap<ColorKey, usize>,
    hexes: HashMap<String, usize>,
    /// The current colors of the rows whose new color was removed (`to: null`, not excluded),
    /// which keep their colors.
    removed_keys: std::collections::HashSet<ColorKey>,
    removed_hexes: std::collections::HashSet<String>,
    /// Set when a colour took a new colour of another model in its own model.
    converted: std::cell::Cell<bool>,
    /// The Global Adjust every mapped colour takes after its row's new colour.
    adjust: GlobalAdjust,
}

impl ColorMap {
    /// `links`: the swatch of each of `rows`' new colours (as many as `rows`, or none); `group`: the
    /// global swatches of the color group being rewritten; `model`: the model rule of a row without
    /// its own; `adjust`: the Global Adjust of each mapped colour.
    fn new(rows: &[Row], method: Method, model: ModelRule, links: &[Option<Link>], group: Vec<GroupSwatch>, adjust: GlobalAdjust) -> Self {
        let mut out = Self {
            rows: vec![],
            links: vec![],
            tos: vec![],
            group,
            keys: HashMap::new(),
            hexes: HashMap::new(),
            removed_keys: Default::default(),
            removed_hexes: Default::default(),
            converted: Default::default(),
            adjust,
        };
        for (n, r) in rows.iter().enumerate().filter(|(_, r)| !r.from.is_empty()) {
            let Some(to) = r.new_color() else {
                if !r.exclude {
                    for m in &r.from {
                        match m {
                            Match::Key(k) => out.removed_keys.insert(*k),
                            Match::Hex(h) => out.removed_hexes.insert(h.clone()),
                        };
                    }
                }
                continue;
            };
            let i = out.rows.len();
            let colors: Vec<Color> = r.from.iter().map(Match::color).collect();
            // A global swatch of the rewritten group that takes another color links nothing, and the
            // row recolors as it would with no swatch (its tint of the swatch left out).
            let link = links.get(n).cloned().flatten().filter(|l| !(l.global && out.group.iter().any(|g| g.name == l.name && g.shown != l.color)));
            // Colors that can't link to the swatch take the row's tint of it too.
            let mapped = link.as_ref().filter(|l| l.global && l.tint < 1.0).map_or(to, |l| to.tinted(l.tint));
            out.rows.push(RowMap::new(method, &colors, mapped).with_own_model(r.model.unwrap_or(model) != ModelRule::Keep));
            // Compared with the group's new colours, which take the adjustment too.
            out.tos.push(adjust.apply(to));
            out.links.push(link);
            for m in &r.from {
                match m {
                    Match::Key(k) => out.keys.entry(*k).or_insert(i),
                    Match::Hex(h) => out.hexes.entry(h.clone()).or_insert(i),
                };
            }
        }
        out
    }

    /// The row of current colour `c`.
    fn row_of(&self, c: Color) -> Option<usize> {
        self.keys.get(&ColorKey::of(&c)).or_else(|| if self.hexes.is_empty() { None } else { self.hexes.get(&c.to_hex()) }).copied()
    }

    fn map(&self, c: Color) -> Color {
        let Some(r) = self.row_of(c).and_then(|i| self.rows.get(i)) else { return c };
        if r.converts(c) {
            self.converted.set(true);
        }
        // An image's pixels take the same inks as a fill of their color, unless the colors are too
        // many to separate one by one.
        let mapped = || self.adjust.apply(r.map(c));
        let new = if self.keys.len() + self.hexes.len() <= MAX_SEPARATED { without_ink_table(mapped) } else { mapped() };
        // Keys round, so a color its row leaves as it is keeps the value the art stores.
        if same_color(new, c) { c } else { new }
    }

    /// Whether the rewritten group gives a color linked to swatch `link`, `c` at `tint` of it,
    /// another color. Compared exactly: tints of two swatch colors can round to one color key.
    fn rewrites(&self, link: Option<&str>, tint: f32, c: Color) -> bool {
        link.and_then(|n| self.group.iter().find(|g| g.name == n)).is_some_and(|g| g.changes && g.shown.tinted(tint) != c)
    }

    /// Recolour a colour that can link to a swatch: a color its row leaves as it is (compared as
    /// color keys) keeps its stored value, tint and link, unless the row links it to another swatch
    /// or tint or the group's rewrite would change it, which only takes its link; a row whose new
    /// colour is a global or spot swatch links its colours to it (at their tints times the row's
    /// tint; shades and other hues stay unlinked), a process swatch gives its colour in its own
    /// model; a color linked to a global swatch of the rewritten group that takes the row's new
    /// color keeps its link (at its tint in the row) when the row gives it the new color in that
    /// color's model and the Global Adjust gives it the swatch's new color at that tint; other rows
    /// map the colour, which loses its link when it changes; a color of a row whose new color was
    /// removed keeps its color and loses its link to a swatch of the group whose rewrite would
    /// change it. True when anything changed.
    fn map_link(&self, c: &mut Color, link: &mut Option<String>, tint: &mut f32) -> bool {
        let Some(i) = self.row_of(*c) else {
            let removed = self.removed_keys.contains(&ColorKey::of(c)) || self.removed_hexes.contains(&c.to_hex());
            if removed && self.rewrites(link.as_deref(), *tint, *c) {
                *link = None;
                return true;
            }
            return false;
        };
        let (Some(row), Some(l)) = (self.rows.get(i), self.links.get(i)) else { return false };
        // The row leaves the color as it is.
        let same = same_color(self.adjust.apply(row.map(*c)), *c);
        let rewritten = self.rewrites(link.as_deref(), *tint, *c);
        if same && !rewritten {
            match l {
                // The color is linked to the row's swatch already, at its tint. Exact asks for the
                // swatch in full, which the color alone does not show: every tint of white is white.
                Some(l)
                    if l.global
                        && l.tint >= 1.0
                        && link.as_deref() == Some(l.name.as_str())
                        && (*tint >= 1.0 || !row.in_full())
                        && near(l.color.tinted(*tint), *c) =>
                {
                    return false;
                }
                Some(_) => {}
                None => {
                    if row.converts(*c) {
                        self.converted.set(true);
                    }
                    return false;
                }
            }
        }
        if l.is_none()
            && let Some(g) = link.as_deref().and_then(|n| self.group.iter().find(|g| g.name == n))
            // The key of the swatch's own color is that color, as for the group.
            && self.tos.get(i).is_some_and(|to| unrounded(*to, g.own) == g.color)
            && !row.converts(*c)
            && let Some(t) = row.tint(*c).map(|t| t.clamp(0.0, 1.0))
            && (self.adjust.is_identity() || same_ink(self.adjust.apply(row.map(*c)), g.shown.tinted(t)))
        {
            let shown = g.shown.tinted(t);
            let changed = *tint != t || *c != shown;
            (*c, *tint) = (shown, t);
            return changed;
        }
        let new = match (l, row.tint(*c)) {
            (Some(l), Some(t)) if l.global => {
                let t = (t * l.tint).clamp(0.0, 1.0);
                let shown = l.color.tinted(t);
                let changed = link.as_deref() != Some(l.name.as_str()) || *tint != t || *c != shown;
                (*c, *link, *tint) = (shown, Some(l.name.clone()), t);
                return changed;
            }
            (Some(l), Some(t)) => l.color.tinted(t),
            _ => {
                if row.converts(*c) {
                    self.converted.set(true);
                }
                self.adjust.apply(row.map(*c))
            }
        };
        // A color its row leaves as it is, also as a tint of the row's process swatch, keeps its
        // stored value. It still loses its link to a swatch of the rewritten group when the rewrite
        // would give it another color.
        if same_color(new, *c) || (same && new.model() == c.model()) {
            return rewritten && link.take().is_some();
        }
        *c = new;
        *link = None;
        true
    }
}

/// Whether `a` and `b` are the same color but for the rounding of color keys.
fn near(a: Color, b: Color) -> bool {
    ColorKey::of(&a).near(&ColorKey::of(&b))
}

fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "recolor.apply";
    let method = method_param(p, C, Method::Exact)?;
    let palette = super::swatchlib::limit_param(s, p, C)?;
    let mut rows = parse_rows(p, C)?;
    let adjust = adjust_param(p, C)?;
    // With Limit to Library a row's new colour takes the Global Adjust before it snaps, so the art
    // still takes the library's colours; otherwise every colour the rows map takes it.
    let mapped_adjust = if palette.is_some() { GlobalAdjust::default() } else { adjust };
    if let Some(pl) = &palette {
        for r in &mut rows {
            r.to = r.to.map(|c| pl.nearest(adjust.apply(c)));
        }
    }
    // With Limit to Library, a row's new colour is a swatch of the library: the art takes that
    // swatch (a spot colour stays a spot colour), which joins the document's swatches.
    let lib_swatches = match str_param(p, "limitTo").filter(|k| !k.is_empty()) {
        Some(k) => super::swatchlib::library_swatches(s, k).unwrap_or_default(),
        None => vec![],
    };
    // A row's own `swatch`, the one its new color was picked from: of the swatches with its name, the
    // first with the row's new color (as a color key, which rounds), when that one is a global or
    // spot swatch and no Global Adjust changes the colors the row maps. A swatch or library that is
    // not there (deleted since the pick) links nothing, and the result names it. Limit to Library's
    // swatch of that color comes first.
    let mut not_found: Vec<String> = vec![];
    let picked: Vec<Option<Swatch>> = rows
        .iter()
        .map(|r| {
            let (lib, name) = r.swatch.as_ref()?;
            let list = super::swatchlib::library_swatches(s, lib).filter(|l| l.iter().any(|w| w.name == *name));
            if list.is_none() {
                not_found.push(name.clone());
            }
            let to = r.new_color()?;
            let w = list?.into_iter().find(|w| w.name == *name && w.paint.color().is_some_and(|c| same_color(c, to)))?;
            Some(w).filter(|w| (w.global || w.spot) && mapped_adjust.is_identity())
        })
        .collect();
    // A row with no current colors recolors nothing, so its swatch does not join the document.
    let row_swatches: Vec<Option<Swatch>> = rows
        .iter()
        .zip(picked)
        .map(|(r, own)| {
            r.new_color().filter(|_| !r.from.is_empty()).and_then(|c| lib_swatches.iter().find(|w| w.paint.color() == Some(c)).cloned().or(own))
        })
        .collect();
    // While an object of a dynamic symbol instance's art is selected, the selection is refused, as
    // `selected_roots` refuses it.
    super::edit::refuse_symbol_part(s)?;
    let ids = s.doc()?.selection.objects.clone();
    let left = {
        let st = s.doc()?;
        left_out(&st.doc, st.isolation, &super::edit::roots_in_paint_order(&st.doc, &ids))
    };
    let group = text_param(p, "group", C)?;
    if ids.is_empty() && group.is_none() {
        return Err(bad(C, "select artwork to recolour, or give a colour `group`"));
    }
    let scope =
        Scope { fill: true, stroke: true, images: switch_or(p, "includeImages", true, C)?, patterns: switch_or(p, "includePatterns", true, C)? };
    let label = if ids.is_empty() { "Edit Color Group" } else { "Recolor Artwork" };
    // `model`: keep each colour's model (default), take the new colour's own, or the document's.
    // A given `model` must be a string; only a missing one means "keep". A row's own `model`
    // takes its place for that row.
    let model = ModelRule::param(p, C)?.unwrap_or(ModelRule::Keep);
    let mode_model = s.doc()?.doc.color_mode.model();
    for r in rows.iter_mut().filter(|r| r.model.unwrap_or(model) == ModelRule::Document) {
        r.to = r.to.map(|c| c.in_model_separated(mode_model));
    }
    let doc_model = (model == ModelRule::Document).then_some(mode_model);
    // The colours a colour group takes follow the model too (`document` converts them).
    let in_doc_model = |c: Color| doc_model.map_or(c, |m| c.in_model_separated(m));
    let group_colors = match crate::cmd::given(p, "groupColors") {
        None => None,
        Some(Value::Array(cs)) => Some(cs),
        Some(_) => return Err(bad(C, "`groupColors` must be an array")),
    };
    // The places of groupColors are those of the group's color swatches: a gradient, pattern or
    // None swatch keeps its place and paint. A null removes the color swatch at its place, and
    // "keep" leaves it its color, without the Global Adjust.
    let own: Vec<Color> = match group {
        Some(g) => s
            .doc()?
            .doc
            .swatch_groups
            .iter()
            .find(|x| x.name == g)
            .map(|g| g.swatches.iter().filter_map(|w| w.paint.color()).collect())
            .unwrap_or_default(),
        None => vec![],
    };
    let new: Vec<Option<Color>> = match group_colors {
        Some(cs) => cs
            .iter()
            .enumerate()
            .map(|(i, v)| match v {
                Value::Null => Ok(None),
                // Past the group's color swatches it adds nothing.
                Value::String(k) if k == "keep" => Ok(own.get(i).copied()),
                // In the order a row's new color takes them, so the same color given to both stays
                // the same: the library's nearest color, the document's model, the adjustment.
                v => color_value(v)
                    .map(|c| palette.as_ref().map_or(c, |pl| pl.nearest(adjust.apply(c))))
                    .map(|c| Some(mapped_adjust.apply(in_doc_model(c))))
                    .ok_or_else(|| bad(C, format!("bad colour {v} in groupColors"))),
            })
            .collect::<Result<_>>()?,
        // A row with no current colors gives the group no color, unless it is a color added to
        // the group: those follow the colors of the rows with current colors.
        None => rows
            .iter()
            .filter(|r| !r.from.is_empty())
            .chain(rows.iter().filter(|r| r.from.is_empty() && r.added))
            .filter_map(Row::new_color)
            .map(|c| Some(mapped_adjust.apply(c)))
            .collect(),
    };
    // A color key rounds, so the key of a swatch's own color leaves the swatch that color.
    let new: Vec<Option<Color>> = new.into_iter().enumerate().map(|(i, c)| c.map(|c| own.get(i).map_or(c, |o| unrounded(c, *o)))).collect();
    let rename = text_param(p, "rename", C)?;
    let colorized_ok = super::paint::check_colorized(&s.doc()?.doc).is_ok();
    let (changed, edit, added, converted, not_changed, committed) = edit_if_changed(s, label, |now, d| {
        // The rows' library swatches join the document (one it has with that name and colour is
        // used as it is).
        let mut added = vec![];
        // Each library swatch added under a free name, with its library name: rows that took two
        // library swatches of one name both find theirs again.
        let mut renamed: Vec<(String, Swatch)> = vec![];
        let links: Vec<Option<Link>> = row_swatches
            .iter()
            .zip(&rows)
            .map(|(w, row)| {
                let w = w.as_ref()?;
                // A swatch is the same one when its paint, Global and spot are.
                let alike = |x: &Swatch| x.paint == w.paint && x.global == w.global && x.spot == w.spot;
                let name = match d.swatch(&w.name) {
                    Some(x) if alike(x) => w.name.clone(),
                    _ => match renamed.iter().find(|(_, x)| x.name == w.name && alike(x)) {
                        Some((name, _)) => name.clone(),
                        None => {
                            let name = d.free_swatch_name(&w.name);
                            d.swatches.push(Swatch { name: name.clone(), ..w.clone() });
                            added.push(name.clone());
                            renamed.push((name.clone(), w.clone()));
                            name
                        }
                    },
                };
                let color = d.global_color(&name).filter(|_| w.global).or(w.paint.color())?;
                Some(Link { name, global: w.global, color, tint: row.tint })
            })
            .collect();
        // The group's global swatches that its rewrite gives a color: art linked to one of them
        // whose row's new color is that color stays linked. No art is linked to a later swatch of a
        // name.
        let kept: Vec<GroupSwatch> = group
            .and_then(|g| d.swatch_groups.iter().enumerate().find(|(_, x)| x.name == g))
            .map(|(gi, g)| {
                g.swatches
                    .iter()
                    .zip(super::swatch::firsts_of_names(d, gi))
                    .filter_map(|(w, first)| Some((w, first, w.paint.color()?)))
                    .zip(&new)
                    .filter(|((w, first, _), _)| *first && w.global && !w.is_reserved())
                    .filter_map(|((w, _, own), c)| {
                        let color = (*c)?;
                        let shown = d.linked_color(color, w.spot);
                        Some(GroupSwatch { name: w.name.clone(), own, color, shown, changes: shown != d.linked_color(own, w.spot) })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let map = ColorMap::new(&rows, method, model, &links, kept, mapped_adjust);
        let f = |c: Color| map.map(c);
        let lf = |c: &mut Color, link: &mut Option<String>, tint: &mut f32| map.map_link(c, link, tint);
        // The objects left out whose colors the pass would change, with the colors they show now.
        // The trial pass does not count towards the note on color models.
        let before: Vec<(NodeId, Vec<Color>, bool)> = Recolor::with_links(scope, &f, &lf)
            .would_change(d, &left)
            .into_iter()
            .filter_map(|(id, hidden)| Some((id, shown_colors(d, d.node(id)?), hidden)))
            .collect();
        map.converted.set(false);
        let changed = keeping_series_paint(d, &ids, |d| Recolor::with_links(scope, &f, &lf).run(d, &ids))?;
        let edit = group.map(|g| super::swatch::rewrite_group(d, g, &new, true, rename, C)).transpose()?;
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(C, e))?;
        // Rewriting the group's swatches can change the colors of art linked to them, left out or
        // not, and of the patterns it uses. Art that only loses its link keeps its colors and is
        // counted.
        let not_changed = NotChanged::of(
            before.iter().filter(|(id, colors, _)| d.node(*id).is_some_and(|now| shown_colors(d, now) == *colors)).map(|(_, _, hidden)| *hidden),
        );
        // Rewriting the group's swatches and relinking its art are not counted in `changed`, so a
        // pass that counts nothing compares the documents.
        let any = changed > 0 || !added.is_empty() || *d != *now;
        Ok(((changed, edit, added, map.converted.get(), not_changed, any), any))
    })?;
    let mut out = json!({ "changed": changed, "swatches": added });
    not_changed.report(&mut out);
    if !not_found.is_empty() {
        out["swatchesNotFound"] = json!(not_found);
    }
    if let Some(e) = edit {
        e.defaults(s, committed)?;
        out["relinked"] = json!(e.relinked());
    }
    if converted {
        out["note"] = json!(
            "some colours kept their own colour model, so the new colour was converted into it and may look different; \
             pass model \"new\" (the new colour's model) or \"document\" (the document's colour mode) to change the model"
        );
    }
    Ok(out)
}

fn randomize(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "recolor.randomize";
    let rows = parse_rows(p, C)?;
    let mut rng = Rng::new(super::menucmds::whole_or(p, "seed", 0, C)?);
    let (order, saturation_brightness) = (switch_or(p, "order", true, C)?, switch_or(p, "saturationBrightness", false, C)?);
    // Each new color with its row's tint, model and swatch: a tint and a swatch move with their
    // color, and go when the color changes; a model moves with its color. A row with no current
    // colors recolors nothing, so it keeps its new color and takes no other row's.
    let takes = |r: &Row| !r.from.is_empty() && r.new_color().is_some();
    type New = (Color, f32, Option<ModelRule>, Option<(String, String)>);
    let mut news: Vec<New> = rows.iter().filter(|r| takes(r)).filter_map(|r| r.new_color().map(|c| (c, r.tint, r.model, r.swatch.clone()))).collect();
    if order {
        rng.shuffle(&mut news);
    }
    if saturation_brightness {
        news = news
            .into_iter()
            .map(|(c, tint, model, swatch)| {
                let n = rng.saturation_brightness(c);
                if ColorKey::of(&n) == ColorKey::of(&c) { (n, tint, model, swatch) } else { (n, 1.0, model, None) }
            })
            .collect();
    }
    let mut news = news.into_iter();
    let map: Vec<Value> = rows
        .iter()
        .map(|r| {
            let (to, tint, model, swatch) = if takes(r) {
                news.next().map_or((None, 1.0, None, None), |(c, t, m, w)| (Some(c), t, m, w))
            } else {
                (r.to, r.tint, r.model, r.swatch.clone())
            };
            let mut row = json!({"from": r.from.iter().map(Match::to_json).collect::<Vec<_>>(), "to": to.as_ref().map(key_str)});
            if r.exclude {
                row["exclude"] = json!(true);
            }
            if tint < 1.0 {
                row["tint"] = json!(f64::from((tint * 10_000.0).round()) / 100.0);
            }
            if let Some(m) = model {
                row["model"] = json!(m.id());
            }
            if let Some((library, name)) = swatch {
                row["swatch"] = json!({"name": name, "library": library});
            }
            if r.added {
                row["added"] = json!(true);
            }
            row
        })
        .collect();
    Ok(json!({ "map": map }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, BezPath, FillRule, Shape, shapes};
    use vectorcraft_doc::{Appearance, ImageBlob, MAX_SYMBOL_NODES, PatternDef, Symbol};

    use super::*;

    include!("../tests/support/cmd/recolor/tests.rs");

    const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
    const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

    /// A 10 pt square from (`x`, 0) painted `fill`.
    fn square(d: &mut Document, x: f64, fill: Paint) -> Arc<Node> {
        let p = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        Arc::new(Node::path(d.alloc_id(), p, Appearance::basic(fill, Paint::None, 0.0)))
    }

    /// Past the limit, a map reads an image's pixels from the ink table, whether its rows hold color
    /// keys, hexes or both.
    #[test]
    fn a_map_of_many_hexes_or_keys_reads_the_ink_table() {
        use vectorcraft_color::cms::{Cms, ColorSettings, with_active, with_ink_table};
        let to = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        // The most saturated color, which the hue shift turns the others from, then the one tested and
        // paler ones that fill the map up.
        let color = Color::rgb8(83, 170, 223);
        let current = |n: usize| {
            let fill = (0..n - 2).map(|i| Color::rgb8(128, 128 + (i / 100) as u8, 128 + (i % 100) as u8));
            [Color::rgb8(255, 0, 255), color].into_iter().chain(fill).collect::<Vec<_>>()
        };
        let pixel = |n: usize, hexes: usize| {
            let from =
                current(n).iter().enumerate().map(|(i, c)| if i < hexes { Match::Hex(c.to_hex()) } else { Match::Key(ColorKey::of(c)) }).collect();
            let row = Row { from, to: Some(to), exclude: false, tint: 1.0, model: None, added: false, swatch: None };
            let map = ColorMap::new(&[row], Method::HueShift, ModelRule::New, &[None], vec![], GlobalAdjust::default());
            assert_eq!(map.keys.len() + map.hexes.len(), n);
            with_ink_table(|| map.map(color))
        };
        with_active(Arc::new(Cms::new(&ColorSettings::default()).unwrap()), || {
            let row = RowMap::new(Method::HueShift, &current(2), to).with_own_model(true);
            let (exact, table) = (row.map(color), with_ink_table(|| row.map(color)));
            assert_ne!(exact, table, "the table mixes this color");
            for hexes in [0, 2048, usize::MAX] {
                assert_eq!(pixel(MAX_SEPARATED, hexes), exact, "{hexes} hexes, at the limit");
                assert_eq!(pixel(MAX_SEPARATED + 1, hexes), table, "{hexes} hexes, past the limit");
            }
        });
    }

    /// Clipping regions too complex to combine leave their art out and are reported, unlike regions that lie
    /// apart. Art that the regions would hide anyway, or that paints nothing, is not reported. An object
    /// counts where its effects, or those of the group around it, draw it.
    #[test]
    fn clipping_regions_that_cannot_be_combined_are_reported() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars = (0..1100)
            .map(|i| f64::from(i) * 0.5)
            .flat_map(|at| [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)])
            .flat_map(|r| shapes::rectangle(r).subpaths)
            .collect();
        let mut d = Document::new(600.0, 600.0);
        let red = square(&mut d, 20.0, Paint::solid(RED));
        let outside = square(&mut d, 200.0, Paint::solid(RED));
        let unpainted = square(&mut d, 20.0, Paint::None);
        let unpainted_left = square(&mut d, -200.0, Paint::None);
        let unpainted_right = square(&mut d, 200.0, Paint::None);
        let transformed = |n: &Node, params: Value| {
            let mut n = n.clone();
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            n
        };
        let moved = |n: &Node, by: f64| transformed(n, json!({"moveH": by}));
        let mut group = |members: &[&Arc<Node>]| Node::group(d.alloc_id(), members.iter().copied().cloned().collect());
        let (inside_group, outside_group) = (group(&[&red]), group(&[&outside]));
        // The unpainted member places the group in the region, where its red member is hidden.
        let hidden_group = group(&[&unpainted, &Arc::new(Node { visible: false, ..Node::clone(&red) })]);
        // Only the unpainted member lies in the region.
        let mixed_group = group(&[&unpainted, &outside]);
        // The first member clips the red one away.
        let mut clipped = |clip: &Arc<Node>, art: &Arc<Node>| {
            let mut n = group(&[clip, art]);
            if let NodeKind::Group { clip, .. } = &mut n.kind {
                *clip = true;
            }
            Arc::new(n)
        };
        let (clip_inside, clip_outside) = (clipped(&unpainted, &outside), clipped(&unpainted_right, &red));
        let (holds_clip_inside, holds_clip_outside) = (group(&[&clip_inside]), group(&[&clip_outside]));
        // Scaled about the middle of both members, the red one lands in the region.
        let wide_group = group(&[&unpainted_left, &outside]);
        let moved_out = [
            moved(&red, 180.0),
            moved(&inside_group, 180.0),
            moved(&hidden_group, 1.0),
            moved(&mixed_group, 1.0),
            moved(&clip_inside, 1.0),
            moved(&holds_clip_inside, 1.0),
            moved(&holds_clip_outside, 1.0),
        ];
        let moved_in =
            [moved(&outside, -180.0), moved(&outside_group, -180.0), moved(&mixed_group, -180.0), transformed(&wide_group, json!({"scaleH": 10.0}))];
        let square = |x: f64| (Rect::new(x, 0.0, x + 100.0, 100.0).to_path(0.1), FillRule::NonZero);
        let bars = (craft_geom::PathData::new(bars).to_bezpath(), FillRule::NonZero);
        for (outer, inner, limited) in [
            (vec![square(200.0)], square(0.0), false),
            (vec![], bars.clone(), false),
            (vec![square(0.0)], bars.clone(), true),
            (vec![bars], square(0.0), true),
        ] {
            let mut t = Theme::new(&d);
            t.clip = Some(outer);
            t.clip_to(vec![inner]);
            assert_eq!(t.clip, Some(vec![]), "limited: {limited}");
            for hidden in [&*outside, &*unpainted].into_iter().chain(&moved_out) {
                t.read(hidden, None, 0);
                assert!(!t.clip_work_limited.get(), "no art was left out yet: {:?}", hidden.id);
            }
            for shown in std::iter::once(&*red).chain(&moved_in) {
                t.clip_work_limited.set(false);
                t.read(shown, None, 0);
                assert_eq!((t.clip_work_limited.get(), t.objects), (limited, 0), "{:?}", shown.id);
            }
            // In a marquee, only the art that it takes counts: the red member is drawn from 20 to 30.
            for (x, taken) in [(22.0, true), (40.0, false), (205.0, false)] {
                t.clip_work_limited.set(false);
                t.note_refused(&moved_in[2], Some(Rect::new(x, 0.0, x + 5.0, 5.0)));
                assert_eq!(t.clip_work_limited.get(), limited && taken, "marquee at {x}");
            }
            // A group whose effects make more copies than there is room for counts where its members lie.
            for (group, meets) in [(&mixed_group, true), (&outside_group, false)] {
                t.clip_work_limited.set(false);
                let copied = transformed(group, json!({"moveH": 1.0, "copies": 9}));
                let measured = vectorcraft_doc::live::with_inner_placement_work(&mut 5, || {
                    t.note_refused(&copied, None);
                    ((), 0)
                });
                assert_eq!((measured.is_none(), t.clip_work_limited.get()), (limited, limited && meets), "{:?}", group.id);
            }
        }
    }

    /// An opacity mask that cannot be combined with the clipping path around it is reported for a
    /// visible object only.
    #[test]
    fn a_mask_that_cannot_be_combined_is_reported_for_visible_art_only() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars = (0..1100)
            .map(|i| f64::from(i) * 0.5)
            .flat_map(|at| [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)])
            .flat_map(|r| shapes::rectangle(r).subpaths)
            .collect();
        let mut d = Document::new(600.0, 600.0);
        let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let mask = Node::path(d.alloc_id(), craft_geom::PathData::new(bars), white);
        let mut masked = Node::clone(&square(&mut d, 20.0, Paint::solid(RED)));
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        for (visible, opacity, limited) in [(true, 1.0, true), (false, 1.0, false), (true, 0.0, false)] {
            (masked.visible, masked.opacity) = (visible, opacity);
            let mut t = Theme::new(&d);
            t.clip = Some(vec![(Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1), FillRule::NonZero)]);
            t.read(&masked, None, 0);
            assert_eq!(t.clip_work_limited.get(), limited, "visible: {visible}, opacity: {opacity}");
        }
    }

    /// Exhausted clipping work excludes unchecked art, empty masks and counters.
    #[test]
    fn exhausted_theme_budget_keeps_evaluated_clipping_constraints() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 20.0, Paint::solid(RED));
        let area = Some(Rect::new(20.0, 0.0, 30.0, 10.0));
        let mut t = Theme::new(&d);
        t.work.set(THEME_WORK);
        for bounds in [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 0.0, 30.0, 10.0)] {
            t.clip = Some(vec![(bounds.to_path(0.1), FillRule::NonZero)]);
            assert!(!t.shows(&red, area), "unchecked artwork is left out");
            assert!(t.clip_work_limited.get(), "incomplete visibility is reported");
        }
        let mut hole = Rect::new(0.0, -10.0, 40.0, 20.0).to_path(0.1);
        hole.extend(Rect::new(15.0, -5.0, 35.0, 15.0).to_path(0.1).elements().iter().copied());
        t.clip = Some(vec![(hole, FillRule::EvenOdd)]);
        assert!(!t.shows(&red, area), "a marquee wholly in a counter reads no color");
        t.clip = Some(vec![]);
        assert!(!t.shows(&red, area), "an empty mask stays empty after budget exhaustion");
        t.clip = None;
        assert!(t.shows(&red, area), "unclipped artwork remains readable");
    }

    /// Bounding-box rejection and non-path artwork share the clipping work limit with paths.
    #[test]
    fn clipping_region_scans_share_the_theme_work_budget() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 20.0, Paint::solid(RED));
        let group = Node::group(d.alloc_id(), vec![red.clone()]);
        let mut t = Theme::new(&d);
        for n in [&*red, &group] {
            t.work.set(0);
            t.clip_work_limited.set(false);
            t.clip = Some(vec![(Rect::new(20.0, 0.0, 30.0, 10.0).to_path(0.1), FillRule::NonZero)]);
            assert!(t.shows(n, None), "visible art is checked while work remains");
            assert!(t.work.get() > 0, "both object kinds charge their region scans");
            assert!(!t.clip_work_limited.get(), "complete checks do not report a limit");
            t.clip = Some(vec![(Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1), FillRule::NonZero)]);
            let before = t.work.get();
            assert!(!t.shows(n, None), "a disjoint region hides the art");
            assert!(t.work.get() > before, "bounding-box misses also cost work");
            t.work.set(THEME_WORK - 1);
            let before = t.work.get();
            for _ in 0..32 {
                assert!(!t.shows(n, None), "unaffordable region scans leave art out");
            }
            assert_eq!(t.work.get(), before, "repeated denied scans do no geometry work");
            assert!(t.clip_work_limited.get(), "incomplete reads are reported");
        }
    }

    /// A union's later regions and outline sampling must fit even when its first region shows.
    #[test]
    fn clipping_region_reservations_stop_before_unaffordable_geometry() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 20.0, Paint::solid(RED));
        let region = (Rect::new(20.0, 0.0, 30.0, 10.0).to_path(0.1), FillRule::NonZero);
        let cost = region.0.elements().len();
        let mut t = Theme::new(&d);
        t.clip = Some(vec![region.clone(), region.clone()]);
        t.work.set(THEME_WORK - cost);
        assert!(!t.shows(&red, None), "a matching first region does not bypass the union's cost");
        assert!(t.work.get() <= THEME_WORK, "reservation never overshoots the limit");
        assert!(t.clip_work_limited.get());
        t.clip = Some(vec![region]);
        t.work.set(THEME_WORK - cost);
        t.clip_work_limited.set(false);
        assert!(!t.shows(&red, None), "outline samples need their own reservation");
        assert!(t.work.get() <= THEME_WORK, "sampling never overshoots the limit");
        assert!(t.clip_work_limited.get());
    }

    /// Symbol `name` whose art is a group of `art`, and an instance of it.
    fn symbol(d: &mut Document, name: &str, art: Vec<Arc<Node>>) -> Arc<Node> {
        let group = Node::group(d.alloc_id(), art);
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(group) });
        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY }))
    }

    fn has(t: &Theme, c: Color) -> bool {
        t.samples.iter().any(|(s, _)| ColorKey::of(s) == ColorKey::of(&c))
    }

    /// The symbol instances read share one limit on the objects they place: with room for one
    /// instance's art (a group and a square, 2 objects), the first instance is read and the
    /// second, of another symbol, is left out.
    #[test]
    fn symbol_instances_share_one_limit_on_placed_objects() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 0.0, Paint::solid(RED));
        let a = symbol(&mut d, "Red", vec![red]);
        let blue = square(&mut d, 20.0, Paint::solid(BLUE));
        let b = symbol(&mut d, "Blue", vec![blue]);
        let mut t = Theme::new(&d);
        t.symbol_nodes = MAX_SYMBOL_NODES - 3;
        t.read(&a, None, 0);
        t.read(&b, None, 0);
        assert!(has(&t, RED), "the first instance fits");
        assert!(!has(&t, BLUE), "the second does not");
        assert_eq!(t.symbol_nodes, MAX_SYMBOL_NODES - 1);
    }

    /// An instance left out at the limit shows nothing, so its own paints are left out too.
    #[test]
    fn an_instance_past_the_limit_gives_none_of_its_own_paints() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 0.0, Paint::solid(RED));
        let mut inst = (*symbol(&mut d, "Red", vec![red])).clone();
        inst.appearance = Appearance::basic(Paint::solid(BLUE), Paint::None, 0.0).into();
        let mut t = Theme::new(&d);
        t.read(&inst, None, 0);
        assert!(has(&t, BLUE), "the instance's own fill, with room for its art");
        let mut t = Theme::new(&d);
        t.symbol_nodes = MAX_SYMBOL_NODES - 1;
        t.read(&inst, None, 0);
        assert!(t.samples.is_empty() && t.objects == 0, "nothing past the limit: {:?}", t.samples);
    }

    /// An instance placed through 9-slice guides charges the clipping work of its own box and of its
    /// placed art, and nothing more for art without hidden template layers: with room for exactly
    /// that, its color is read.
    #[test]
    fn an_instance_with_guides_charges_no_clipping_work_for_template_layers_it_lacks() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 20.0, Paint::solid(RED));
        let inst = symbol(&mut d, "Red", vec![red]);
        d.set_symbol_nine_slice("Red", Some(Default::default()));
        let placed = d.place_symbol_art("Red", &d.symbols[0].art, Affine::IDENTITY).unwrap();
        for hide_templates in [false, true] {
            let theme = |work: usize| {
                let mut t = Theme::new(&d);
                t.hide_templates = hide_templates;
                t.clip = Some(vec![(Rect::new(0.0, 0.0, 50.0, 50.0).to_path(0.1), FillRule::NonZero)]);
                t.work.set(work);
                t
            };
            let mut alone = theme(0);
            assert!(alone.shows(&inst, None));
            alone.read(&placed, None, 1);
            let needed = alone.work.get();
            assert!(needed > 0 && has(&alone, RED));
            let mut t = theme(THEME_WORK - needed);
            t.read(&inst, None, 0);
            assert!(has(&t, RED), "the art fits in the limit, templates hidden: {hide_templates}");
            assert!(!t.clip_work_limited.get(), "nothing was left out, templates hidden: {hide_templates}");
            assert_eq!(t.work.get(), THEME_WORK, "templates hidden: {hide_templates}");
        }
    }

    /// An instance without 9-slice guides is counted as the renderer counts it, without the art of
    /// its opacity masks: a square with a mask of 6 objects places 2.
    #[test]
    fn an_instance_is_counted_without_its_mask_art() {
        let mut d = Document::new(100.0, 100.0);
        let leaf = square(&mut d, 0.0, Paint::solid(BLUE));
        let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(d.alloc_id(), vec![leaf; 5]), true);
        mask.disabled = true;
        let mut red = (*square(&mut d, 0.0, Paint::solid(RED))).clone();
        red.extras_mut().mask = Some(Box::new(mask));
        let inst = symbol(&mut d, "Masked", vec![Arc::new(red)]);
        let mut t = Theme::new(&d);
        t.symbol_nodes = MAX_SYMBOL_NODES - 3;
        t.read(&inst, None, 0);
        assert!(has(&t, RED));
        assert_eq!(t.symbol_nodes, MAX_SYMBOL_NODES - 1);
    }

    /// Nested instances charge the limit at every level: a tree of four leaf instances (5
    /// objects) whose leaves place 2 objects each places 13 objects in all, and with 9 objects of
    /// room it places the tree and two of its leaves.
    #[test]
    fn nested_symbol_instances_charge_every_level() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 0.0, Paint::solid(RED));
        let leaf = symbol(&mut d, "Leaf", vec![red]);
        let tree = symbol(&mut d, "Tree", vec![leaf; 4]);
        let mut t = Theme::new(&d);
        t.read(&tree, None, 0);
        assert_eq!(t.symbol_nodes, 13);
        let mut t = Theme::new(&d);
        t.symbol_nodes = MAX_SYMBOL_NODES - 9;
        t.read(&tree, None, 0);
        assert_eq!(t.symbol_nodes, MAX_SYMBOL_NODES, "the tree and two leaves");
        assert!(has(&t, RED));
    }

    /// Patterns `P0` to `P{n}`: each tile a group holding a square filled with the next pattern,
    /// the last a red square. Gives a square filled with `P0`.
    fn pattern_chain(d: &mut Document, n: usize) -> Arc<Node> {
        let fill = |i: usize| Paint::Pattern { pattern: format!("P{i}"), xf: Affine::IDENTITY };
        for i in 0..=n {
            let inner = if i == n { square(d, 0.0, Paint::solid(RED)) } else { square(d, 0.0, fill(i + 1)) };
            let tile = Arc::new(Node::group(d.alloc_id(), vec![inner]));
            d.patterns.push(PatternDef::new(&format!("P{i}"), vec![tile]));
        }
        square(d, 0.0, fill(0))
    }

    /// Pattern tiles are read one level deeper than the object their pattern fills, so a chain of
    /// patterns shares one limit on depth with the art around it: the end of a chain of 50 is
    /// read, the end of a chain of 200 (two levels for each tile) is not.
    #[test]
    fn pattern_tiles_share_one_depth_limit() {
        let mut d = Document::new(100.0, 100.0);
        let short = pattern_chain(&mut d, 50);
        let mut t = Theme::new(&d);
        t.read(&short, None, 0);
        assert!(has(&t, RED), "a chain of 50");
        let mut d = Document::new(100.0, 100.0);
        let long = pattern_chain(&mut d, 200);
        let p100 = square(&mut d, 0.0, Paint::Pattern { pattern: "P100".into(), xf: Affine::IDENTITY });
        let mut t = Theme::new(&d);
        t.read(&long, None, 0);
        assert!(!has(&t, RED), "a chain of 200 passes {MAX_THEME_DEPTH} levels");
        // The patterns cut short there are read again when used less deep: from P100 the end is
        // 100 patterns away.
        t.read(&p100, None, 0);
        assert!(has(&t, RED), "P100 read again at the top");
    }

    /// How many objects [`several_colors`] read on this thread.
    fn several_reads() -> usize {
        SEVERAL_COLORS_READS.with(std::cell::Cell::get)
    }

    /// Whether more than one color is used ([`Session::several_colors_used`]), checked against the
    /// length of `recolor.colors`'s list, with how many objects the answer read.
    fn several(s: &mut Session, what: &str) -> (bool, usize) {
        let before = several_reads();
        let several = s.several_colors_used();
        let reads = several_reads() - before;
        let listed = s.execute("recolor.colors", &json!({})).unwrap()["colors"].as_array().map_or(0, Vec::len);
        assert_eq!(several, listed > 1, "{what}: {listed} colors listed");
        (several, reads)
    }

    /// The Recolor quick action asks on every change whether the selection uses more than one
    /// color. The answer matches `recolor.colors`, pattern tiles and Select All's objects included,
    /// and the objects are read only until a second color turns up.
    #[test]
    fn several_colors_stop_at_the_second_color() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let ids: Vec<u64> = (0..30)
            .map(|i| {
                let id =
                    s.execute("shape.rectangle", &json!({"x": 10 + 20 * i, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
                s.execute("paint.setFill", &json!({"ids": [id], "color": "#ff0000"})).unwrap();
                s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
                id
            })
            .collect();
        s.execute("select.all", &json!({})).unwrap();
        assert_eq!(several(&mut s, "one red"), (false, 30), "one color: every object is read");
        // A blue object in the middle: the objects are read up to it, from either end.
        s.execute("paint.setFill", &json!({"ids": [ids[15]], "color": "#0000ff"})).unwrap();
        let (found, reads) = several(&mut s, "a blue in the middle");
        assert!(found && matches!(reads, 15 | 16), "{reads} objects read");
        s.execute("paint.setFill", &json!({"ids": [ids[0], ids[29]], "color": "#00ff00"})).unwrap();
        assert_eq!(several(&mut s, "green at both ends"), (true, 2), "the second object holds the second color");
        s.execute("select.set", &json!({"ids": &ids[1..15]})).unwrap();
        assert!(!several(&mut s, "the red ones").0);
        s.execute("select.none", &json!({})).unwrap();
        assert!(several(&mut s, "Select All's objects").0);

        // A red object filled with a pattern too: its tile's color counts.
        for (tile, expect) in [(BLUE, true), (RED, false)] {
            let filled = NodeId(ids[1]);
            s.edit("t", |d, _| {
                let art = square(d, 0.0, Paint::solid(tile));
                d.patterns.retain(|p| p.name != "Tile");
                d.patterns.push(PatternDef::new("Tile", vec![art]));
                if let Some(n) = d.node_mut(filled) {
                    n.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
                }
                Ok(())
            })
            .unwrap();
            s.execute("select.set", &json!({"ids": [ids[1], ids[2]]})).unwrap();
            assert_eq!(several(&mut s, "a pattern tile").0, expect, "a tile of {tile:?}");
        }
    }

    /// A pattern tile's symbol instances charge the same limit as the art around it.
    #[test]
    fn pattern_tiles_charge_the_symbol_limit() {
        let mut d = Document::new(100.0, 100.0);
        let red = square(&mut d, 0.0, Paint::solid(RED));
        let inst = symbol(&mut d, "Red", vec![red]);
        d.patterns.push(PatternDef::new("Dots", vec![inst]));
        let art = square(&mut d, 0.0, Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY });
        let mut t = Theme::new(&d);
        t.read(&art, None, 0);
        assert!(has(&t, RED));
        assert_eq!(t.symbol_nodes, 2, "the tile's instance placed a group and a square");
        let mut t = Theme::new(&d);
        t.symbol_nodes = MAX_SYMBOL_NODES - 1;
        t.read(&art, None, 0);
        assert!(!has(&t, RED), "no room for the tile's instance");
    }

    /// A read of all of `blob`, placed at the origin 1 pt a pixel, inside a clipping path over
    /// it of `elements` path elements.
    fn clipped(blob: &ImageBlob, size: f64, elements: usize) -> ImageRead<'_> {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        let steps = elements.saturating_sub(4).max(1);
        for i in 1..=steps {
            bp.line_to((size * i as f64 / steps as f64, 0.0));
        }
        bp.line_to((size, size));
        bp.line_to((0.0, size));
        bp.close_path();
        ImageRead {
            blob,
            map: craft_geom::Homography::from_affine(Affine::IDENTITY),
            size: (size, size),
            area: None,
            clip: Some(vec![(bp, FillRule::NonZero)]),
            colorize: None,
        }
    }

    #[test]
    fn image_theme_keeps_display_and_working_sample_bins_distinct() {
        use crate::tests::{TAGGED_INK, prophoto_png};
        use vectorcraft_color::cms;

        let [r, g, b] = TAGGED_INK;
        let profile = cms::icc_bytes(cms::SRGB).unwrap();
        let pixels = craft_image_codecs::Image::from_u8(16, 16, craft_image_codecs::ChannelLayout::Rgba, [r, g, b, 255].repeat(256))
            .unwrap()
            .with_icc(Some(profile.to_vec()));
        let display = ImageBlob::png(craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap());
        let working = ImageBlob::png(prophoto_png(16, 16, |_, _| [r, g, b, 255]));
        let (_, embedded, model) = display.grid_samples_with_profile(1, 1).unwrap();
        assert_eq!(embedded.as_deref(), Some(profile.as_ref()));
        assert_eq!(model, cms::ProfileKind::Rgb);
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let d = Document::new(100.0, 100.0);
            let mut theme = Theme::new(&d);
            theme.images = vec![clipped(&display, 16.0, 1), clipped(&working, 16.0, 1)];
            theme.read_images();
            let raw = Color::rgb8(r, g, b);
            let expected = Color::from_display_rgb(TAGGED_INK.map(|v| f32::from(v) / 255.0));
            assert_ne!(ColorKey::of(&raw), ColorKey::of(&expected));
            assert_eq!(theme.objects, 2);
            assert_eq!(theme.samples.len(), 2);
            assert!(has(&theme, raw));
            assert!(has(&theme, expected));
            assert!(theme.samples.iter().all(|(_, weight)| (*weight - 1.0).abs() < 1e-6));
        });
    }

    #[test]
    fn image_theme_keeps_other_profile_samples_distinct_from_identical_raw_bytes() {
        use crate::tests::{TAGGED_INK, prophoto_png};
        use vectorcraft_color::cms;

        let [r, g, b] = TAGGED_INK;
        let display = blob([r, g, b, 255], 16);
        let tagged = ImageBlob::png(prophoto_png(16, 16, |_, _| [r, g, b, 255]));
        let settings = cms::ColorSettings { rgb: cms::SRGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let d = Document::new(100.0, 100.0);
            let mut theme = Theme::new(&d);
            theme.images = vec![clipped(&display, 16.0, 1), clipped(&tagged, 16.0, 1)];
            theme.read_images();
            let src = cms::icc::builtin_rgb(cms::PROPHOTO_RGB).unwrap().bytes().unwrap();
            let image = image::load_from_memory(&tagged.bytes).unwrap();
            let converted = vectorcraft_doc::source_icc::in_srgb(image, Some(&src)).into_rgba8();
            let [r2, g2, b2, _] = converted.get_pixel(0, 0).0;
            let raw = Color::rgb8(r, g, b);
            let expected = Color::rgb8(r2, g2, b2);
            assert_ne!(ColorKey::of(&raw), ColorKey::of(&expected));
            assert_eq!(theme.objects, 2);
            assert_eq!(theme.samples.len(), 2);
            assert!(has(&theme, raw));
            assert!(has(&theme, expected));
            assert!(theme.samples.iter().all(|(_, weight)| (*weight - 1.0).abs() < 1e-6));
        });
    }

    /// The reads of one image inside clip groups share the work limit: three reads of a 64 px
    /// image, each inside a clipping path of 3,000 elements, test at most [`THEME_WORK`] elements
    /// in all and still read the image.
    #[test]
    fn reads_of_one_image_share_the_clip_work_limit() {
        read_one_image_clip_budget();
    }

    #[test]
    fn clip_budget_fixture_keeps_its_rgb_expectations_under_another_active_profile() {
        use vectorcraft_color::cms;

        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            assert_ne!(ColorKey::of(&Color::from_display_rgb([1.0, 0.0, 0.0])), ColorKey::of(&RED));
            read_one_image_clip_budget();
        });
    }

    /// These direct image-read fixtures use exact sRGB ColorKeys. Scope the conversion so
    /// concurrent document-profile tests cannot change the working space underneath them.
    fn read_images_in_srgb(theme: &mut Theme) -> usize {
        use vectorcraft_color::cms;

        let settings = cms::ColorSettings { rgb: cms::SRGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || theme.read_images())
    }

    fn read_one_image_clip_budget() {
        let d = Document::new(100.0, 100.0);
        let red = blob([255, 0, 0, 255], 64);
        let mut t = Theme::new(&d);
        t.images = (0..3).map(|_| clipped(&red, 64.0, 3000)).collect();
        let tested = read_images_in_srgb(&mut t);
        assert!(tested > 0 && tested <= THEME_WORK, "{tested} elements tested");
        assert!(has(&t, RED));
    }

    /// A read of an image outside clip groups keeps its own pixel budget when another read of the
    /// same image inside a clip group gets only two pixels: the blue 8 px block in the corner of a
    /// red 64 px image is still read.
    #[test]
    fn unclipped_reads_keep_their_budget_beside_clipped_reads() {
        let d = Document::new(100.0, 100.0);
        let red = blob([255, 0, 0, 255], 64);
        let mut png = Vec::new();
        {
            let __dyn: image::DynamicImage =
                (image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba(if x >= 56 && y >= 56 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }))).into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| png.extend_from_slice(&__b))
        }
        .unwrap();
        let corner = ImageBlob::png(png);
        let mut t = Theme::new(&d);
        let whole = ImageRead { clip: None, ..clipped(&corner, 64.0, 4) };
        // The red read leaves 6,400 elements of work; 3,200 elements a pixel leave two pixels.
        t.images = vec![clipped(&red, 64.0, 3900), whole, clipped(&corner, 64.0, 3200)];
        let tested = read_images_in_srgb(&mut t);
        assert!(tested <= THEME_WORK, "{tested} elements tested");
        assert!(has(&t, BLUE), "the read outside clip groups samples the whole image");
    }

    /// When the work left can't test a pixel of every clipped read of an image, the reads that fit
    /// are still read: with 6,400 elements left, a read of a blue image inside a clipping path
    /// of 5,000 elements is read beside one of 2,000 elements, which is left out.
    #[test]
    fn clipped_reads_that_fit_the_work_left_are_read() {
        let d = Document::new(100.0, 100.0);
        let (red, blue) = (blob([255, 0, 0, 255], 64), blob([0, 0, 255, 255], 64));
        let mut t = Theme::new(&d);
        t.images = vec![clipped(&red, 64.0, 3900), clipped(&blue, 64.0, 5000), clipped(&blue, 64.0, 2000)];
        let tested = read_images_in_srgb(&mut t);
        assert!(tested <= THEME_WORK, "{tested} elements tested");
        assert!(has(&t, BLUE), "the read that fits is read");
    }

    /// Past the work limit, the reads of an image inside clip groups are left out: a red image
    /// inside a clipping path of 3,900 elements takes nearly all of it, and a blue image after it,
    /// inside one of 100,000 elements, is not read.
    #[test]
    fn clipped_image_reads_past_the_work_limit_are_left_out() {
        let d = Document::new(100.0, 100.0);
        let (red, blue) = (blob([255, 0, 0, 255], 64), blob([0, 0, 255, 255], 64));
        let mut t = Theme::new(&d);
        t.images = vec![clipped(&red, 64.0, 3900), clipped(&blue, 64.0, 100_000)];
        let tested = read_images_in_srgb(&mut t);
        assert!(tested <= THEME_WORK, "{tested} elements tested");
        assert!(has(&t, RED));
        assert!(!has(&t, BLUE), "the blue image is past the limit");
    }
}
