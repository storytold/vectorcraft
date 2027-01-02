//! The SVG writer.

use craft_svg::tree::usvg;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use craft_geom::shapes::KAPPA;
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, SubPath};
use vectorcraft_brush::{restore_strokes_cut, strokes_cut};
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{
    AppearanceItem, Document, FillLayer, LineCap, LineJoin, Node, NodeId, NodeKind, SVG_EVENTS, StrokeAlign, StrokeLayer, TextKind, TextObject, Unit,
};
use vectorcraft_doc::{CharStyle, ImageBlob, Justify, LinkInfo};
use vectorcraft_effects::stroke::{self, Written, WrittenShape, note_lobe_fallback, with_lobe_fallback, without_lobe_fallback};
use vectorcraft_render::addons::halftone::{restore_uncut_strokes, uncut_strokes};

use vectorcraft_text::{FontDb, FontFace};

use crate::{
    EDITING_NS, Encoding, ExportOptions, FNV_SEED, ImageMode, LinkedImage, ObjectIds, Output, Profile, Styling, base64_encode, body_hash, fmt_num,
    fnv1a, fnv1a_from, xml_escape,
};

use craft_svg::write::SvgWriter;

use crate::css::{self, Props, blend_css, css_string};

mod drawn;
mod filter_box;
mod glow;
mod images;
mod nodes;
mod outlined;
mod output;
mod paint;
mod text;
mod variables;

pub(crate) use glow::GLOW_OVER_ART;
pub(crate) use images::SHARED_IMAGE;
use images::{ImageLog, ImageTag};
use nodes::{ArtNesting, MAX_SYMBOL_NEST, SHALLOW_SYMBOL_NEST, UNREADABLE_SYMBOLS};
use nodes::{BlendSearch, BlendsInside, ClipRegions, DrawnRuns, Links, MaskLog, PaintReach, SharedMasks, ShownArt, SymbolDef, SymbolKey};
pub(crate) use nodes::{MASK_FLAGS, MIXES, Reuse, UNPAINTED};
pub(crate) use outlined::{FEATHER, GLOW, OUTLINED};
use output::{entity_value, latin1_refs, valid_xml_value, xml_attr_escape, xml_text};
pub(crate) use output::{object_id_name, sanitize_id};
pub use paint::{CMYK_IMAGES, CMYK_NO_MEMORY, SHARED_IMAGE_SIZE};
pub(crate) use paint::{one_place, shown_gradient, smooth_offset_decimals};
use text::{CarriedFace, FaceKey, FontPlace, FontUse};

/// The space in which a stroke's weight and turns are measured.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum StrokeSpace {
    /// Instances keep the stroke weight. The art of an inline graphic is placed, with its strokes
    /// scaled, before it is written.
    #[default]
    Placed,
    /// Character strokes follow their glyph outlines in text space.
    Text,
}

/// Stands for the prefix of Unique ids until it is known. It is replaced wherever it is in the file,
/// so it is a string that no name, class or text of a drawing holds by chance.
const UNIQUE_PLACEHOLDER: &str = "u_vc_unique_8c1f5e0b27d94a63_-";

/// The source used by an emitted SVG image.
pub enum ImageSource<'a> {
    Pixels(&'a ImageBlob),
    External { link: &'a LinkInfo, blob: Option<&'a ImageBlob> },
}

/// A callback receiving the drawing document, image key and emitted source.
pub type ImageSourceObserver<'a> = dyn Fn(&Document, &str, ImageSource<'_>) + 'a;

pub(crate) type ImageCallbacks<'a> = (Option<&'a ImageSourceObserver<'a>>, Option<&'a dyn Fn(&LinkInfo) -> bool>);

/// Format native path data at SVG Source precision.
pub fn source_path_data(path: &PathData) -> String {
    Writer::write_path_data(path, Affine::IDENTITY, crate::source::DECIMALS)
}

pub(crate) fn export(doc: &Document, opts: &ExportOptions, native: Option<&[u8]>, images: ImageCallbacks<'_>) -> Output {
    let _profiles = vectorcraft_render::keep_cmyk_profiles();
    export_reporting_lobes(doc, opts, native, images, None).0
}

/// [`export_scoped`] with the document's own inks. An outline that kept its inner lobes adds
/// [`stroke::STROKE_OUTLINE_LOBES`] to the warnings.
fn export_reporting_lobes(
    doc: &Document,
    opts: &ExportOptions,
    native: Option<&[u8]>,
    images: ImageCallbacks<'_>,
    limit: Option<usize>,
) -> (Output, HashMap<NodeId, String>, bool) {
    let ((mut out, ids, stopped), fallback) =
        stroke::with_lobe_fallback(|| vectorcraft_doc::symbol_overrides::with_source_inks(|| export_scoped(doc, opts, native, images, limit)));
    if fallback {
        out.warnings.push(stroke::STROKE_OUTLINE_LOBES.into());
    }
    (out, ids, stopped)
}

/// `doc` as SVG Source with `opts`, and whether objects were left out because it passed `limit` bytes.
pub(crate) fn source_projection(doc: &Document, opts: &ExportOptions, limit: Option<usize>) -> (crate::source::Projection, bool) {
    let _lent = FontDb::global().lend_composite_fonts(&doc.composite_fonts);
    let (output, assigned_ids, stopped) = export_reporting_lobes(doc, opts, None, (None, None), limit);
    (crate::source::Projection { source: output.svg, assigned_ids, warnings: output.warnings }, stopped)
}

/// The file, the ids its objects got, and whether it stopped at `limit` bytes ([`write`]).
fn export_scoped(
    doc: &Document,
    opts: &ExportOptions,
    native: Option<&[u8]>,
    images: ImageCallbacks<'_>,
    limit: Option<usize>,
) -> (Output, HashMap<NodeId, String>, bool) {
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    // Live geometry effects (Roughen, Warp, Offset Path, Effect → Pathfinder…) export as their result.
    // An instance of a symbol whose art has such effects is written as that art placed by the
    // instance and then baked, as the canvas draws it; other symbols keep one `<symbol>` def.
    // Hidden layers and objects are written when the options keep them; layers that do not print
    // always are. SVG Tiny files hold no opacity masks. `native` (Preserve Editing) is the document
    // as it is, with its live effects.
    let hidden = opts.hidden_layers;
    let masks = opts.profile != Profile::Tiny12;
    let layers = vectorcraft_effects::WrittenLayers { hidden, non_printing: true, hidden_objects: hidden, masks, tiles: true };
    let baked = vectorcraft_effects::bake_document_placing_symbols(&vectorcraft_brush::with_placed_brushes(doc), true, layers);
    let (source, doc) = (doc, baked.as_ref().unwrap_or(doc));
    let unique = opts.object_ids == ObjectIds::Unique;
    // Unique ids: write the body once with a placeholder prefix ([`UNIQUE_PLACEHOLDER`]),
    // hash the result, and replace the placeholder with the computed prefix in a single pass.
    let id_prefix = if unique { UNIQUE_PLACEHOLDER } else { "" };
    let (observe, verified) = images;
    let (uncut_before, cut_before) = (uncut_strokes(), strokes_cut());
    let written = |symbols| {
        restore_uncut_strokes(uncut_before);
        restore_strokes_cut(cut_before);
        let seen = std::cell::RefCell::new(vec![]);
        let note = |_: &Document, key: &str, image: ImageSource<'_>| seen.borrow_mut().push(SeenImage::of(key, image));
        let noted = observe.map(|_| &note as &ImageSourceObserver<'_>);
        let limits = Limits { bytes: limit, symbols };
        let ((out, ids, end), kept_lobes) =
            without_lobe_fallback(|| with_lobe_fallback(|| write(doc, source, opts, native, id_prefix, (noted, verified), limits)));
        Attempt { out, ids, end, seen: seen.take(), kept_lobes, uncut: uncut_strokes(), cut: strokes_cut() }
    };
    let mut attempt = written(MAX_SYMBOL_NEST);
    // Many nested symbols can take a file past the limits of import, with filters, masks and groups in each,
    // several instances in each, or a large pattern in many copies. Fewer symbols are then written inside one
    // another, if import reads that file. If it reads neither, the whole one is kept, with a warning.
    if attempt.end.deep_symbols && !attempt.end.stopped && crate::import::refused(&attempt.out.svg) {
        let shallow = written(SHALLOW_SYMBOL_NEST);
        if crate::import::refused(&shallow.out.svg) {
            // SVG Source edits the open document and is not opened as a file.
            if !opts.editor_markers {
                attempt.out.warnings.push(UNREADABLE_SYMBOLS.into());
            }
        } else {
            attempt = shallow;
        }
    }
    let Attempt { mut out, ids, end, seen, kept_lobes, uncut, cut } = attempt;
    restore_uncut_strokes(uncut);
    restore_strokes_cut(cut);
    if kept_lobes {
        note_lobe_fallback();
    }
    if let Some(observe) = observe {
        for image in &seen {
            image.report(doc, observe);
        }
    }
    if end.stopped {
        return (out, ids, true);
    }
    if unique {
        let prefix = format!("u{:010x}-", fnv1a(out.svg.as_bytes()) & 0xff_ffff_ffff);
        out.svg = out.svg.replace(UNIQUE_PLACEHOLDER, &prefix);
    }
    // The marks of outlined effects hash the finished art. The hash for the knockouts takes in the marks.
    let outlined = out.svg.contains(OUTLINED).then(|| crate::import::hashed_outlines(&parse(&out.svg)?)).flatten();
    let has_outlined = outlined.is_some();
    out.svg = outlined.unwrap_or(out.svg);
    let knockouts = knockouts_value(&out.svg).and_then(|_| knockout_hash(&parse(&out.svg)?));
    if let Some((at, hash)) = &knockouts {
        out.svg.replace_range(at.clone(), hash);
    }
    if (unique || has_outlined || knockouts.is_some()) && opts.preserve_editing && native.is_some() {
        update_editing_hash(&mut out.svg);
    }
    (out, ids, false)
}

/// The XML of `svg`, an exported file. (However deep its elements nest: import may read them deeper
/// on another platform.)
fn parse(svg: &str) -> Option<usvg::roxmltree::Document<'_>> {
    let opts = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    usvg::roxmltree::Document::parse_with_options(svg, opts).ok()
}

/// Where the root element's [`KNOCKOUTS`] value is in `svg`. `None` without the attribute.
fn knockouts_value(svg: &str) -> Option<std::ops::Range<usize>> {
    let open = format!(" {KNOCKOUTS}=\"");
    let root_start = svg.find("<svg")?;
    let (root, _) = svg[root_start..].split_once('>')?;
    let start = root_start + root.find(&open)? + open.len();
    Some(start..start + svg[start..].find('"')?)
}

/// [`knockouts_value`] in the text of `xml`, and the hash of the text around that value and outside
/// the `<metadata>` elements, with each CRLF and lone CR counted as a line feed.
fn knockout_hash(xml: &usvg::roxmltree::Document) -> Option<(std::ops::Range<usize>, String)> {
    let svg = xml.input_text();
    let value = knockouts_value(svg)?;
    let mut parts = vec![svg.get(..value.start)?];
    let mut from = value.end;
    for metadata in xml.descendants().filter(|n| n.has_tag_name((crate::import::SVG_NS, "metadata"))) {
        let range = metadata.range();
        // One inside another is left out with it, and one from an entity is in the DTD's text.
        if range.start >= from {
            parts.push(svg.get(from..range.start)?);
            from = range.end;
        }
    }
    parts.push(svg.get(from..)?);
    let hash = parts
        .iter()
        .flat_map(|part| part.split("\r\n").flat_map(|s| s.split('\r')).enumerate().flat_map(|(i, s)| [if i > 0 { "\n" } else { "" }, s]))
        .fold(FNV_SEED, |h, part| fnv1a_from(h, part.as_bytes()));
    Some((value, format!("{hash:016x}")))
}

/// Is the text of `xml` as export wrote it, so that the groups marked with [`KNOCKOUT`] still hold
/// the elements of a knockout group and the masks marked `knockout` ([`MASK_FLAGS`]) still hide what
/// the elements above them knock out? (Line endings and the metadata aside.)
pub(crate) fn knockouts_intact(xml: &usvg::roxmltree::Document) -> bool {
    knockout_hash(xml).is_some_and(|(at, hash)| xml.input_text().get(at) == Some(&*hash))
}

/// After replacing the unique placeholder prefix or the value of [`OUTLINED`] or [`KNOCKOUTS`], recompute the
/// editing body hash so that `editing(&svg).unwrap().intact` remains valid when
/// `preserve_editing` is enabled.
fn update_editing_hash(svg: &mut String) {
    let Some(xml) = parse(svg) else { return };
    let Some(el) = xml.descendants().find(|n| n.tag_name().namespace() == Some(EDITING_NS) && n.tag_name().name() == "document") else { return };
    let (Some(old_h), Some(meta)) = (el.attribute("hash"), el.parent_element()) else { return };
    let r = meta.range();
    let (head, tail) = (svg.get(..r.start).unwrap_or(""), svg.get(r.end..).unwrap_or(""));
    let new_h = body_hash(&[head, tail]);
    if new_h != old_h {
        *svg = svg.replacen(&format!("hash=\"{old_h}\""), &format!("hash=\"{new_h}\""), 1);
    }
}

/// The unit and suffix an export without `units` writes the root size in: the document's SVG unit
/// ([`Unit::svg_unit`]), or points when the document is in points and the SVG it was opened from
/// gave its size in points ([`Document::svg_size_in_points`], #11605). `None`: bare numbers, one
/// per point.
fn native_size_unit(doc: &Document) -> Option<(Unit, &'static str)> {
    match doc.units.svg_unit() {
        Some(unit) => Some((unit, unit.svg_suffix()?)),
        None => (doc.units == Unit::Points && doc.svg_size_in_points).then_some((Unit::Points, "pt")),
    }
}

/// Format physical dimensions (inches, mm, cm) with enough precision and significant digits
/// that small nonzero sizes do not round to zero or distort relative aspect ratio.
fn physical_num(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "0".into();
    }
    let leading_zeros = (-v.log10().floor() as i32).max(0);
    let decimals = (leading_zeros + 3).max(3);
    if decimals > 14 { format!("{v:e}") } else { fmt_num(v, decimals as u8) }
}

/// A file that [`write`] made, with what it reports. That is passed on only for the file that is kept.
struct Attempt {
    out: Output,
    ids: HashMap<NodeId, String>,
    end: End,
    seen: Vec<SeenImage>,
    /// Whether an outline in it kept its lobes ([`note_lobe_fallback`]).
    kept_lobes: bool,
    /// The count of [`uncut_strokes`] after it.
    uncut: u64,
    /// The count of [`strokes_cut`] after it.
    cut: u64,
}

/// An image that [`write`] put in a file, for the [`ImageSourceObserver`].
struct SeenImage {
    key: String,
    /// The link of an [`ImageSource::External`].
    link: Option<LinkInfo>,
    blob: Option<ImageBlob>,
}

impl SeenImage {
    fn of(key: &str, image: ImageSource<'_>) -> Self {
        let (link, blob) = match image {
            ImageSource::Pixels(blob) => (None, Some(blob)),
            ImageSource::External { link, blob } => (Some(link), blob),
        };
        Self { key: key.to_string(), link: link.cloned(), blob: blob.cloned() }
    }

    fn report(&self, doc: &Document, observe: &ImageSourceObserver<'_>) {
        match (&self.link, &self.blob) {
            (Some(link), blob) => observe(doc, &self.key, ImageSource::External { link, blob: blob.as_ref() }),
            (None, Some(blob)) => observe(doc, &self.key, ImageSource::Pixels(blob)),
            (None, None) => {}
        }
    }
}

/// How much [`write`] puts in a file.
struct Limits {
    /// No object is written once the file has more bytes than this.
    bytes: Option<usize>,
    /// How deep symbols may sit in one another's art, at most [`MAX_SYMBOL_NEST`].
    symbols: u32,
}

/// What [`write`] says about the limits.
struct End {
    /// Whether an object was left out at [`Limits::bytes`].
    stopped: bool,
    /// Whether symbols were written deeper in one another than [`SHALLOW_SYMBOL_NEST`].
    deep_symbols: bool,
}

/// `doc` as SVG with `opts`, the native file `native` embedded for Preserve Editing, its generated
/// ids starting with `id_prefix`. `source` is the document before its effects were baked. The file
/// stays within `limits`.
fn write(
    doc: &Document,
    source: &Document,
    opts: &ExportOptions,
    native: Option<&[u8]>,
    id_prefix: &str,
    (observe_image, verified_image_link): ImageCallbacks<'_>,
    limits: Limits,
) -> (Output, HashMap<NodeId, String>, End) {
    let rect = opts
        .artboard
        .and_then(|i| doc.artboards.get(i))
        .map(|a| a.rect)
        .or(opts.art_bounds)
        .or_else(|| doc.art_bounds())
        .or_else(|| doc.artboards.first().map(|a| a.rect))
        .unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
    let mut w = Writer {
        doc,
        opts,
        decimals: opts.decimals,
        xf: if opts.editor_markers { Affine::IDENTITY } else { Affine::translate((-rect.x0, -rect.y0)) },
        body: String::new(),
        defs: String::new(),
        classes: Vec::new(),
        class_text: 0,
        class_ids: HashMap::new(),
        user_class_prefixes: HashSet::new(),
        used_ids: HashSet::new(),
        identified: HashSet::new(),
        next_suffix: HashMap::new(),
        next_fresh: HashMap::new(),
        linked_names: HashSet::new(),
        names: HashMap::new(),
        depth: 1,
        patterns: HashMap::new(),
        period_room: Default::default(),
        period_copies: Default::default(),
        gradients: HashMap::new(),
        pattern_nest: 0,
        pattern_reach: 0,
        filter_context: FilterContext::default(),
        brushes: Default::default(),
        brush_effects: Default::default(),
        knockout: doc.page_knockout,
        knockout_restores: true,
        knockout_unrestored: false,
        knockout_isolates: doc.page_isolate,
        marked_knockouts: false,
        knockout_levels: 0,
        knockout_through: false,
        wrapped: false,
        blends_on_import: false,
        hidden: false,
        lowest: false,
        definition_blends: None,
        shared_blends: HashMap::new(),
        blends_inside: Default::default(),
        clip_regions: Default::default(),
        changed_paths: Default::default(),
        symbol_blends: Default::default(),
        blend_search: Default::default(),
        type_runs: Default::default(),
        anonymous: false,
        suppress_identity: false,
        links: Links::default(),
        identified_elsewhere: HashSet::new(),
        type_frames: false,
        knockout_filters: HashMap::new(),
        masks: MaskLog::default(),
        shared_masks: SharedMasks::new(),
        region_boxes: None,
        art_reach: HashMap::new(),
        warnings: vec![],
        setting_notes: vec![],
        written_type: crate::WrittenType::default(),
        outlined_type: false,
        id_prefix,
        limit: limits.bytes,
        stopped: false,
        linked: Vec::new(),
        observe_image,
        verified_image_link,
        instance_xf: Affine::IDENTITY,
        outer_xf: Affine::IDENTITY,
        placed_patterns: 0,
        placed_symbols: 0,
        warp_patterns: HashMap::new(),
        stroke_instance_xf: Affine::IDENTITY,
        around_stretch: 1.0,
        fine_clips: 0,
        canvas_space: CanvasSpace::default(),
        stroke_space: StrokeSpace::Placed,
        group_xf: Affine::IDENTITY,
        stroke_first: false,
        exact_type: false,
        symbols: HashMap::new(),
        symbol_has_placements: HashMap::new(),
        symbol_lookup: doc.symbol_boxes().with_brush_check(vectorcraft_brush::is_brush).with_drawn_tiles(vectorcraft_brush::drawn_tile),
        symbol_nest: 0,
        max_symbol_nest: limits.symbols,
        symbol_reach: 0,
        art_cut: false,
        cut_symbols: 0,
        symbol_nodes: 0,
        symbol_text: 0,
        symbol_objects: 0,
        inline_graphic: None,
        inline_nest: 0,
        inline_reach: 0,
        fonts: Vec::new(),
        font_places: HashMap::new(),
        layout_fonts: Default::default(),
        whole_fonts: Default::default(),
        face_names: HashMap::new(),
        carried: Vec::new(),
        images: ImageLog::default(),
        colorized: HashMap::new(),
        layer_nest: 0,
        wrapped_layer: None,
        guide_marks: HashMap::new(),
        non_latin1_names: false,
        foreign_ns: BTreeMap::new(),
        bound: HashMap::new(),
        bound_type: Default::default(),
        spot_swatches: doc.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect(),
        converted_colors: HashSet::new(),
        noted_sources: paint::SourceInkLists::default(),
    };
    w.assign_name_ids();
    w.assign_guide_marks();
    w.assign_bound_ids(source);
    // Page Isolated Blending / Page Knockout Group: the page content is one isolated group.
    let page_group = doc.page_isolate || doc.page_knockout;
    if page_group {
        let a = w.attrs(&vec![("isolation", "isolate".into())]);
        w.line(&format!("<g{a}>"));
        w.depth += 1;
    }
    w.children(&doc.layers);
    if page_group {
        w.depth -= 1;
        w.line("</g>");
    }
    w.place_images();

    // Include Variable Data, once the body has written the bound objects' ids.
    let variables = w.variable_sets();
    let class_prefix = (opts.styling == Styling::InternalCss && !w.classes.is_empty()).then(|| w.class_prefix());
    if let Some(prefix) = &class_prefix {
        w.defs = w.defs.replace(CLASS_PREFIX_SLOT, prefix);
        w.body = w.body.replace(CLASS_PREFIX_SLOT, prefix);
    }
    // XML names cannot use character references. Preserve names that Latin-1 cannot encode.
    let encoding = if opts.encoding == Encoding::Latin1 && w.non_latin1_names {
        w.note_setting("Unicode data attribute names require UTF-8; SVG was written in UTF-8");
        Encoding::Utf8
    } else {
        opts.encoding
    };
    let nl = if opts.minify { "" } else { "\n" };
    let mut svg = SvgWriter::fragment();
    // A file in neither UTF-8 nor UTF-16 must name its encoding.
    if !opts.minify || encoding == Encoding::Latin1 {
        svg.decl(encoding.xml_name(), nl);
    }
    if opts.styling == Styling::StyleEntities && !w.classes.is_empty() {
        let entities = w
            .classes
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{}<!ENTITY st{} \"{}\">", w.indent(1), i + 1, entity_value(c)))
            .collect::<Vec<_>>()
            .join(nl);
        svg.doctype_internal("svg", &entities, nl);
    }
    // A positive pixel size that the chosen decimals round to 0 is written with enough digits to stay positive.
    let nonzero = |v: f64, s: String| if v > 0.0 && s == "0" { physical_num(v) } else { s };
    let size_unit = if opts.responsive || opts.units.is_some() { None } else { native_size_unit(doc) };
    // A root sized in a physical unit keeps its significant digits ([`physical_num`]); the viewBox
    // keeps as many, or a tiny side's ratio to the other differs between the two and readers
    // scale the art out of shape.
    let (ww, hh) = if size_unit.is_some() {
        (physical_num(rect.width()), physical_num(rect.height()))
    } else {
        (nonzero(rect.width(), w.num(rect.width())), nonzero(rect.height(), w.num(rect.height())))
    };
    let mut root = svg.root().attr("xmlns:xlink", "http://www.w3.org/1999/xlink");
    if let Some(prefix) = &class_prefix {
        root = root.attr(GENERATED_CLASSES, format_args!("{prefix}:{}", w.classes.len()));
    }
    if w.marked_knockouts {
        root = root.attr(KNOCKOUTS, "");
    }
    for (ns, prefix) in &w.foreign_ns {
        root = root.attr(&format!("xmlns:{prefix}"), ns);
    }
    if w.tiny() {
        root = root.attr("version", "1.2").attr("baseProfile", "tiny");
    }
    if !opts.responsive {
        // Explicit SVG Options override the document unit; absence keeps its native save behavior.
        if let Some(unit) = opts.units {
            // Pixels are written bare at one per point.
            let (width, height) =
                (nonzero(rect.width(), unit.length(rect.width(), opts.decimals)), nonzero(rect.height(), unit.length(rect.height(), opts.decimals)));
            root = root.attr("width", &width).attr("height", &height);
        } else if let Some((unit, suffix)) = size_unit {
            let w_val = physical_num(unit.from_pt(rect.width()));
            let h_val = physical_num(unit.from_pt(rect.height()));
            root = root.attr("width", format_args!("{w_val}{suffix}")).attr("height", format_args!("{h_val}{suffix}"));
        } else {
            root = root.attr("width", &ww).attr("height", &hh);
        }
    }
    let (x, y) = if opts.editor_markers { (rect.x0, rect.y0) } else { (0.0, 0.0) };
    root.attr("viewBox", format_args!("{x} {y} {ww} {hh}")).open();
    let mut out = svg.as_str().to_string();
    out.push_str(nl);
    let fonts = w.font_faces();
    if !w.defs.is_empty() || class_prefix.is_some() || !fonts.is_empty() {
        out.push_str(&w.indent(1));
        out.push_str(&format!("<defs>{nl}"));
        if class_prefix.is_some() || !fonts.is_empty() {
            out.push_str(&w.indent(2));
            out.push_str("<style>");
            let classes =
                class_prefix.iter().flat_map(|prefix| w.classes.iter().enumerate().map(move |(i, c)| format!(".{prefix}-{}{{{c}}}", i + 1)));
            for rule in classes.chain(fonts) {
                out.push_str(&format!("{nl}{}{}", w.indent(3), xml_escape(&rule)));
            }
            out.push_str(&format!("{nl}{}</style>{nl}", w.indent(2)));
        }
        out.push_str(&w.defs);
        out.push_str(&w.indent(1));
        out.push_str(&format!("</defs>{nl}"));
    }
    // An artboard exported on its own is named after it (#3544), else after the document.
    // A name that is blank once the characters XML can't hold are dropped falls back too.
    let board = opts.artboard.filter(|_| opts.artboard_title).and_then(|i| doc.artboards.get(i)).map(|a| xml_text(&a.name));
    let title = board.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| xml_text(doc.info_title()));
    if !title.is_empty() {
        out.push_str(&w.indent(1));
        out.push_str(&format!("<title>{title}</title>{nl}"));
    }
    // File Info's description.
    if !doc.metadata.description.trim().is_empty() {
        out.push_str(&w.indent(1));
        out.push_str(&format!("<desc>{}</desc>{nl}", xml_text(&doc.metadata.description)));
    }
    // Window › SVG Interactivity › Link JavaScript Files.
    for file in &doc.svg_scripts {
        if file.is_empty() || !valid_xml_value(file) {
            w.warn("JavaScript files with empty names or invalid XML characters were left out of SVG");
            continue;
        }
        out.push_str(&w.indent(1));
        out.push_str(&format!("<script xlink:href=\"{}\"/>{nl}", xml_attr_escape(file)));
    }
    out.push_str(&variables);
    let latin1 = encoding == Encoding::Latin1;
    if latin1 {
        latin1_refs(&mut out);
        latin1_refs(&mut w.body);
    }
    // The editing data carries a hash of the markup around its `<metadata>`.
    let native = native.filter(|_| opts.preserve_editing).map(|bytes| (bytes, body_hash(&[&out, &w.body, "</svg>", nl])));
    let mut meta = String::new();
    w.metadata(&mut meta, native);
    if latin1 {
        latin1_refs(&mut meta);
    }
    out.push_str(&meta);
    out.push_str(&w.body);
    out.push_str("</svg>");
    out.push_str(nl);
    w.warn_converted_colors();
    let output = Output { svg: out, linked: w.linked, warnings: w.warnings, setting_notes: w.setting_notes, written_type: w.written_type, encoding };
    (output, w.names, End { stopped: w.stopped, deep_symbols: w.symbol_reach > SHALLOW_SYMBOL_NEST + 1 })
}

/// A colorized image's pixels as written: the image's key and size, the color when it is in the
/// pixels, and whether the image is opaque. An opaque image also carries its color's model and
/// component bits, since its midtones are tints in that model, and whether it is in an opacity mask,
/// where a CMYK document shows those tints otherwise.
type ColorizedKey = (String, u32, u32, Option<[u8; 3]>, bool, Option<([u32; 5], bool)>);

pub(crate) const GENERATED_CLASSES: &str = "data-vc-generated-classes";
/// Attribute of the `<g>` elements of a knockout group that import can restore from its elements: a
/// [`KnockoutMark`].
pub(crate) const KNOCKOUT: &str = "data-vc-knockout";

/// What a `<g>` marked with [`KNOCKOUT`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum KnockoutMark {
    /// The `<g>` around the elements of the group. `isolate` is the group's own setting (Isolate
    /// Blending). Export also isolates a group without it when it can't write the elements to blend
    /// with the art below.
    Group { isolate: bool },
    /// The `<g>` around the clipped elements and what the clipping path paints outside the clip, of
    /// a clip group whose own setting isn't to isolate.
    Clip,
    /// The isolated `<g>` that export writes around one element.
    Element,
    /// The `<g>` of a neutral group whose members are elements of the knockout group around it.
    Neutral,
}

impl KnockoutMark {
    /// The value of [`KNOCKOUT`].
    fn label(self) -> &'static str {
        match self {
            Self::Group { isolate: false } => "",
            Self::Group { isolate: true } => "isolate",
            Self::Clip => "clip",
            Self::Element => "element",
            Self::Neutral => "neutral",
        }
    }

    /// The attribute, with a space before it.
    fn attr(self) -> String {
        format!(" {KNOCKOUT}=\"{}\"", self.label())
    }

    /// The mark on element `g`.
    pub(crate) fn of(g: usvg::roxmltree::Node) -> Option<Self> {
        let value = g.attribute(KNOCKOUT)?;
        [Self::Group { isolate: false }, Self::Group { isolate: true }, Self::Clip, Self::Element, Self::Neutral]
            .into_iter()
            .find(|m| m.label() == value)
    }
}

/// Root attribute of a file with a group marked with [`KNOCKOUT`]: the hash of the file
/// ([`knockout_hash`]), which tells import whether another app changed it.
const KNOCKOUTS: &str = "data-vectorcraft-knockouts";
const CLASS_PREFIX_SLOT: &str = "\0vc-css-class\0";

#[derive(Clone, Copy, Default)]
struct FilterContext {
    /// Art that contributes geometry to an emitted live SVG filter's input.
    active: bool,
    /// During a symbol definition, whether the inherited filter changes its art.
    symbol_depends_on_filter: Option<bool>,
}

impl FilterContext {
    fn check_clear_bounds(self) -> bool {
        self.active || self.symbol_depends_on_filter == Some(false)
    }

    fn note_filter_dependent_art(&mut self) {
        if let Some(depends) = &mut self.symbol_depends_on_filter {
            *depends = true;
        }
    }
}

/// How deep the patterns in a `<pattern>` or `<symbol>` definition nest.
#[derive(Clone, Copy)]
struct PatternNesting {
    /// The pattern tiles the definition was written in.
    at: u32,
    /// How many more its content nests, with the definition's own tile.
    levels: u32,
}

impl PatternNesting {
    /// Does the definition show what the content written `at` pattern tiles deep would? One with
    /// patterns written as one color at [`vectorcraft_doc::pattern::MAX_TILE_DEPTH`] does so only as
    /// deep as it is, and another wherever all its patterns stay within that depth.
    fn serves(self, at: u32) -> bool {
        let fits = |at: u32| at + self.levels <= vectorcraft_doc::pattern::MAX_TILE_DEPTH;
        if fits(self.at) { fits(at) } else { at == self.at }
    }
}

/// A `<pattern>` def that was written.
struct WrittenPattern {
    id: String,
    /// How deep its content nests: one whose patterns were cut at the depth limit serves only the
    /// depth it was written at.
    nesting: PatternNesting,
    /// How deep the symbols and inline graphics in the tile nest.
    art: ArtNesting,
    /// The [`Writer::around_stretch`] its clips outside strokes were written for: infinite when it has
    /// none ([`Writer::fine_clips`]).
    fine_for: f64,
    /// The sizes its images were sampled for.
    sampled: SampledFor,
    /// This records the tile's mask context if any gradients depend on it.
    in_mask: Option<bool>,
}

/// The size a space is drawn at: how long a unit along x and along y is, and the cosine of the angle
/// between the two. A turn or a reflection does not change the size.
#[derive(Clone, Copy)]
struct DrawnSize {
    lengths: [f64; 2],
    lean: f64,
}

impl DrawnSize {
    /// The size at which `a` draws its space.
    fn of(a: Affine) -> Self {
        let [a, b, c, d, ..] = a.as_coeffs();
        let (x, y) = (a.hypot(b), c.hypot(d));
        let lean = if x * y > 0.0 { (a * c + b * d) / (x * y) } else { 0.0 };
        Self { lengths: [x, y], lean }
    }

    /// Whether two sizes are equal. Transforms composed in another order can round differently.
    fn same(self, other: Self) -> bool {
        let same = |a: f64, b: f64| (a - b).abs() <= 1e-6 * a.abs().max(b.abs());
        let ([x, y], [across, down]) = (self.lengths, other.lengths);
        same(x, across) && same(y, down) && (self.lean - other.lean).abs() <= 1e-6
    }
}

/// The sizes a definition is drawn at, which its images of gradients are sampled for.
#[derive(Clone, Copy)]
struct ImageSizes {
    /// The size on the canvas, which draws a pattern's tiles as an image. Freeform gradients use it.
    canvas: DrawnSize,
    /// The size on the page. The other gradients use it.
    page: DrawnSize,
}

impl ImageSizes {
    fn of(canvas: Affine, page: Affine) -> Self {
        Self { canvas: DrawnSize::of(canvas), page: DrawnSize::of(page) }
    }
}

/// The sizes the images in a definition were sampled for. A size is `None` when no image depends on it.
#[derive(Clone, Copy)]
struct SampledFor {
    canvas: Option<DrawnSize>,
    page: Option<DrawnSize>,
}

impl SampledFor {
    /// Whether the images are those of a definition drawn at `sizes`.
    fn serves(&self, sizes: &ImageSizes) -> bool {
        self.canvas.is_none_or(|own| own.same(sizes.canvas)) && self.page.is_none_or(|own| own.same(sizes.page))
    }

    /// Ranks smaller sampling shortfall first, then closer lean, then smaller sampling area.
    /// Each space's shortfall multiplies the undersampling factors along its axes. The comparison
    /// uses the largest shortfall, absolute lean difference, and area among the spaces the images use.
    fn fallback_cmp(&self, other: &Self, sizes: &ImageSizes) -> Ordering {
        let shortfall = |sampled: &Self| {
            [(sampled.canvas, sizes.canvas), (sampled.page, sizes.page)]
                .into_iter()
                .filter_map(|(own, want)| {
                    let [x, y] = own?.lengths;
                    let [across, down] = want.lengths;
                    Some((across / x).max(1.0) * (down / y).max(1.0))
                })
                .fold(1.0, f64::max)
        };
        let lean = |sampled: &Self| {
            [(sampled.canvas, sizes.canvas), (sampled.page, sizes.page)]
                .into_iter()
                .filter_map(|(own, want)| Some((own?.lean - want.lean).abs()))
                .fold(0.0, f64::max)
        };
        let area =
            |sampled: &Self| [sampled.canvas, sampled.page].into_iter().flatten().map(|size| size.lengths[0] * size.lengths[1]).fold(0.0, f64::max);
        shortfall(other).total_cmp(&shortfall(self)).then_with(|| lean(other).total_cmp(&lean(self))).then_with(|| area(other).total_cmp(&area(self)))
    }
}

#[cfg(test)]
#[test]
fn a_raster_fallback_prefers_less_undersampling_then_closer_lean_then_smaller_area() {
    let want = ImageSizes::of(Affine::IDENTITY, Affine::scale_non_uniform(128.0, 1.0));
    let sampled = |x, y| SampledFor { canvas: None, page: Some(DrawnSize::of(Affine::scale_non_uniform(x, y))) };
    assert_eq!(sampled(64.0, 1.0).fallback_cmp(&sampled(1.0, 128.0), &want), Ordering::Greater);
    let want = ImageSizes::of(Affine::IDENTITY, Affine::IDENTITY);
    assert_eq!(sampled(2.0, 2.0).fallback_cmp(&sampled(256.0, 256.0), &want), Ordering::Greater);

    let slant = |across| Affine::new([1.0, 0.0, across, 4.0, 0.0, 0.0]);
    let want = ImageSizes::of(slant(3.0), slant(-3.0));
    let sampled = |canvas, page| SampledFor { canvas: Some(DrawnSize::of(canvas)), page: Some(DrawnSize::of(page)) };
    let matching = sampled(slant(3.0), slant(-3.0));
    assert_eq!(matching.fallback_cmp(&sampled(slant(-3.0), slant(-3.0)), &want), Ordering::Greater);
    assert_eq!(matching.fallback_cmp(&sampled(slant(3.0), slant(3.0)), &want), Ordering::Greater);
}

/// How many images that depend on a size were written, and uses of definitions that contain them.
#[derive(Clone, Copy, Default)]
struct SizedImages {
    /// Those that depend on the size on the canvas.
    canvas: usize,
    /// Those that depend on the size on the page.
    page: usize,
}

impl SizedImages {
    /// What a definition written since `before` for `sizes` was sampled for.
    fn sampled_since(self, before: Self, sizes: &ImageSizes) -> SampledFor {
        SampledFor { canvas: (self.canvas > before.canvas).then_some(sizes.canvas), page: (self.page > before.page).then_some(sizes.page) }
    }

    /// Counts a use of a definition whose images were `sampled`.
    fn count(&mut self, sampled: &SampledFor) {
        self.canvas += usize::from(sampled.canvas.is_some());
        self.page += usize::from(sampled.page.is_some());
    }
}

/// How the page and the canvas draw the space that [`Writer::outer_xf`] maps to.
#[derive(Clone, Copy, Default)]
struct ArtPlace {
    /// This maps the space onto the page: the identity outside of symbol definitions, and in one the
    /// size its images are sampled for ([`Writer::symbol_place`]).
    page: Affine,
    /// This maps the space onto the page at the actual size of the instance the symbol definition
    /// was written for, before rounding for image sampling.
    shown: Affine,
    /// This maps the page to the surrounding tile's drawing space ([`vectorcraft_doc::PatternDef::drawn_space`]).
    /// Outside tiles it is the identity, except in a symbol's definition, where it corrects the
    /// rounded page size to the rounded canvas size.
    drawn: Affine,
    /// [`Self::drawn`] for the actual size on the page ([`Self::shown`]) instead of the rounded one: the
    /// two together map the space to the canvas before any rounding for image sampling.
    shown_drawn: Affine,
}

/// How the canvas and the page draw the art being written, which images of gradients are sampled for.
#[derive(Default)]
struct CanvasSpace {
    /// Where the art is drawn.
    place: ArtPlace,
    /// Whether the art uses screen colors, as in an opacity mask or its editing layer.
    in_mask: bool,
    /// Counts the images that depend on the size they are drawn at.
    images: SizedImages,
    /// Counts what a CMYK document shows otherwise in a mask: images of all-Lab freeform gradients,
    /// gradients whose inks mix ([`Writer::note_mask_mix`]), solid colors that show in their inks
    /// ([`Writer::shown_solid`]), and uses of definitions that contain any of them.
    mask_images: usize,
}

/// A container, with the blend modes found in it.
type ContainerBlends = (Arc<Node>, BlendsInside);

struct Writer<'a> {
    doc: &'a Document,
    opts: &'a ExportOptions,
    /// Coordinate precision, increased when an enclosing transform magnifies the user space.
    decimals: u8,
    /// Document → SVG user space (artboard origin translation, symbol instance transforms).
    xf: Affine,
    body: String,
    defs: String,
    /// Unique CSS declaration blocks, in first-use order (used for deterministic output).
    classes: Vec<String>,
    /// The bytes in `classes`.
    class_text: usize,
    /// 1-based class/entity number by declaration; avoids a linear scan for each style.
    class_ids: HashMap<String, usize>,
    user_class_prefixes: HashSet<String>,
    used_ids: HashSet<String>,
    /// The objects whose id an element has already ([`Self::id_attr`]).
    identified: HashSet<NodeId>,
    /// The next suffix to try for a base name, so a repeated name doesn't probe the ones taken again.
    next_suffix: HashMap<String, usize>,
    /// The next number [`Writer::fresh_id`] tries for a prefix (every lower one is taken).
    next_fresh: HashMap<String, usize>,
    /// The names in `linked`.
    linked_names: HashSet<String>,
    names: HashMap<NodeId, String>,
    depth: usize,
    /// `<pattern>` defs by pattern name + placement.
    patterns: HashMap<String, Vec<WrittenPattern>>,
    /// What the `<pattern>` defs that count ([`Self::period_copies`]) may still hold.
    period_room: std::cell::RefCell<paint::PeriodRoom>,
    /// How many copies of its art the def of each pattern holds.
    period_copies: vectorcraft_effects::PeriodCopies,
    /// Gradient def ids by content (everything but the id).
    gradients: HashMap<String, String>,
    /// Pattern tiles being written inside one another.
    pattern_nest: u32,
    /// How deep the patterns in the definition being written reach, counted as
    /// [`Writer::pattern_nest`] is: one past [`vectorcraft_doc::pattern::MAX_TILE_DEPTH`] where one
    /// was cut there.
    pattern_reach: u32,
    filter_context: FilterContext,
    /// Whether the group being written is a knockout group (what its neutral children inherit).
    knockout: bool,
    /// Whether the elements of the knockout group being written, without their masks, are all
    /// import needs to make it a knockout group that looks the same.
    knockout_restores: bool,
    /// Whether the group being written knocks out only because a group around it does that import
    /// can't restore.
    knockout_unrestored: bool,
    /// Whether the group being written is itself set to isolate blending.
    knockout_isolates: bool,
    /// Whether a group marked with [`KNOCKOUT`] was written.
    marked_knockouts: bool,
    /// The masks around the lower elements of knockout groups that hold what is being written.
    /// Symbol definitions, opacity masks and pattern tiles are pictures of their own and start at 0.
    knockout_levels: usize,
    /// Whether the elements of the knockout group being written blend with the art below it
    /// ([`Writer::blending_children`]). In every other one they have nothing below them: SVG
    /// isolates the group.
    knockout_through: bool,
    /// Whether a group that SVG isolates, such as a `<g mask>`, was opened only for the object
    /// written next, which then has nothing below it. [`Writer::node_body`] takes it.
    wrapped: bool,
    /// Set with [`Writer::wrapped`]: whether the object written next blends again once the file is
    /// imported, with the art below the group or with a shadow that the group's filter draws. SVG alone
    /// isolates it then. [`Writer::node_body`] takes it.
    blends_on_import: bool,
    /// Whether the object being written is hidden, a guide or at 0% opacity, or in one that is. The art of a shared
    /// definition starts as visible ([`Writer::shared_art`]).
    hidden: bool,
    /// While the art of a shared definition is written: whether the definition paints nothing below
    /// the object being written, so that it blends only with what is below a use of the definition.
    lowest: bool,
    /// While the art of a shared definition is written: the warnings of [`Writer::warn_blends`]
    /// about it, each with [`Writer::lowest`]. The visible uses of the definition give them, but
    /// those of the lowest art only where something is below the use.
    definition_blends: Option<Vec<(&'static str, bool)>>,
    /// Those warnings by the id of the definition, for the ones that have any.
    shared_blends: HashMap<String, Vec<(&'static str, bool)>>,
    /// What [`Writer::blends_of`] found in each container, by address and whether all brush tiles
    /// count. The container is kept with the result to preserve its address.
    blends_inside: std::cell::RefCell<HashMap<(usize, bool), ContainerBlends>>,
    /// Which groups of clipping pieces have a region to clip to.
    clip_regions: ClipRegions,
    /// Whether blend detection is visiting members whose stroke paths can differ when drawn.
    changed_paths: std::cell::Cell<bool>,
    /// What [`Writer::art_blends`] found in the art of each symbol it looked at, with the overrides on
    /// it, and of each placed file and brush.
    symbol_blends: std::cell::RefCell<HashMap<ShownArt, BlendsInside>>,
    /// The search of symbol, file and brush art under way ([`Writer::search_symbol_art`]).
    blend_search: std::cell::RefCell<Option<BlendSearch>>,
    /// What [`Writer::drawn_runs`] found in the type of each object it laid out, with that type.
    type_runs: std::cell::RefCell<HashMap<vectorcraft_doc::NodeId, (vectorcraft_doc::TextObject, DrawnRuns)>>,
    /// Writing a copy of an object (a knockout mask): no object ids, so they stay unique.
    anonymous: bool,
    /// Suppress duplicate object identity while retaining character links.
    suppress_identity: bool,
    /// The links around the object being written. Opacity masks, knockout shapes and pattern tiles
    /// are pictures of their own and start without any.
    links: Links,
    /// Objects written without their identity, which another element has ([`Writer::identity_hidden`]).
    /// In a clipping group of type that is an object's fill, then its stroke, then its frame.
    identified_elsewhere: HashSet<NodeId>,
    /// Writing the frames that clipping type paints, whose paths are not editable paths of the type.
    type_frames: bool,
    /// The filters that paint knockout shapes black (knockout masks), by the region attributes
    /// they were defined with and the opacity they were made for.
    knockout_filters: HashMap<String, String>,
    /// The masks written with the picture being written, which knockout shapes use again.
    masks: MaskLog,
    /// While a part a clipping path paints is written: the masks its parts share
    /// ([`vectorcraft_doc::OpacityMask::shared_by`]). Empty while mask art is written.
    shared_masks: SharedMasks,
    /// The document's symbol boxes, measured once for every mask and filter region.
    region_boxes: Option<vectorcraft_doc::SymbolBoxes<'a>>,
    /// How far each symbol's art paints past its box, by name, once measured for a region.
    art_reach: HashMap<String, PaintReach>,
    /// The brushes of the document and of its placed files, each looked up when a stroke names it.
    brushes: vectorcraft_brush::BrushLookup,
    /// Applies the live effects in brush art.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    /// Features written approximately (once each).
    warnings: Vec<String>,
    /// Notes on how the options were applied (once each).
    setting_notes: Vec<String>,
    /// How the type was written so far.
    written_type: crate::WrittenType,
    /// Whether the characters of the type object being written became outlines.
    outlined_type: bool,
    /// Prepended to every id and class name ([`ObjectIds::Unique`]).
    id_prefix: &'a str,
    /// No object is written once the file has more bytes than this.
    limit: Option<usize>,
    /// Whether an object was left out at `limit`.
    stopped: bool,
    /// Image files the SVG links to ([`ImageMode::Link`]).
    linked: Vec<LinkedImage>,
    observe_image: Option<&'a ImageSourceObserver<'a>>,
    verified_image_link: Option<&'a dyn Fn(&LinkInfo) -> bool>,
    /// The transform of the symbol instances written out as their own art around the object
    /// being written (document space; identity outside them, in symbol defs and in pattern tiles).
    instance_xf: Affine,
    /// How the user space being written in is placed on the page: the transforms of the pattern
    /// tiles, groups and text elements around it (in a symbol def, the size and turn it is written
    /// for).
    outer_xf: Affine,
    /// How many pattern defs were written for a placement of their own ([`Writer::pattern_def`]).
    placed_patterns: u32,
    /// How many symbol defs were written for a size or turn of their own ([`Writer::symbol_use`]).
    placed_symbols: u32,
    /// Whether the art of each pattern looked at so far can hold the pieces of a bent image.
    warp_patterns: HashMap<String, bool>,
    /// The placement of the instances written out as their own art around the current art, relative
    /// to the current definition. Art placed before it is written starts again from identity.
    stroke_instance_xf: Affine,
    /// How much the patterns and the groups of scaled type around the current art enlarge it, which
    /// [`Self::xf`] leaves out: clips outside strokes are as fine as both ask for.
    around_stretch: f64,
    /// The clips outside strokes that depend on [`Self::around_stretch`], written or used again so far
    /// (SVG Tiny).
    fine_clips: usize,
    /// How the canvas draws the art being written.
    canvas_space: CanvasSpace,
    /// How the strokes of the current art follow its placement.
    stroke_space: StrokeSpace,
    /// The transform of the group that type is being written in (the identity outside such a group):
    /// images of gradients are sampled for the size it draws them at.
    group_xf: Affine,
    /// Whether the characters being written have their stroke under their fill.
    stroke_first: bool,
    /// Whether the `<text>` being written has its transform at full precision.
    exact_type: bool,
    /// What each symbol's instances can share, by name, appearance and applicable depth.
    symbols: HashMap<SymbolKey, SymbolDef>,
    /// Whether a modified definition can write another symbol and is therefore depth-sensitive.
    symbol_has_placements: HashMap<String, bool>,
    /// The document's symbols, found by name ([`vectorcraft_doc::SymbolBoxes::symbol`]) in time
    /// independent of how many symbols the document holds.
    symbol_lookup: vectorcraft_doc::SymbolBoxes<'a>,
    /// Symbols being written inside one another (instances nested deeper are left out: a symbol
    /// can't contain itself).
    symbol_nest: u32,
    /// The most that `symbol_nest` may be for an instance to be written ([`Limits::symbols`]).
    max_symbol_nest: u32,
    /// The most instances in one another that were written so far, those in the definitions they share
    /// included. Within a symbol or pattern definition being written, the most with one in it, or 0 where
    /// it has none.
    symbol_reach: u32,
    /// Whether art in the symbol or pattern definition being written was left out because symbols or inline
    /// graphics were nested too deep there.
    art_cut: bool,
    /// How many symbol and pattern definitions were written without such art.
    cut_symbols: u32,
    /// The objects in the placed art of the 9-slice instances written so far (see
    /// [`vectorcraft_doc::charge_symbol_art`]).
    symbol_nodes: u64,
    /// The text that copies of symbol art have added to the file
    /// ([`Writer::start_symbol_copy`]).
    symbol_text: usize,
    /// The objects in those copies, which count as a byte each toward the same limit.
    symbol_objects: usize,
    /// An inline graphic in type is being written, and its type scales the strokes in its art by
    /// this ([`vectorcraft_doc::InlinePlacement::stroke_scale`]). Its symbol's 9-slice guides do not
    /// apply, as on the canvas.
    inline_graphic: Option<f64>,
    /// Inline graphics being written in the type of one another's art, at most
    /// [`nodes::MAX_INLINE_NEST`].
    inline_nest: u32,
    /// The most inline graphics in one another, counted as [`Self::symbol_reach`] counts instances.
    inline_reach: u32,
    /// The characters type uses from each face ([`ExportOptions::embed_fonts`]).
    fonts: Vec<FontUse>,
    /// Where each face and description is in [`Self::fonts`].
    font_places: HashMap<FontPlace, usize>,
    /// The ids of the fonts whose layout features some type of the document needs, once one is looked up
    /// ([`Writer::fonts_with_layout`]).
    layout_fonts: std::cell::OnceCell<BTreeSet<u32>>,
    /// Whether the file can hold each font whole, by font id, once it has been tried
    /// ([`Writer::can_hold_whole_font`]).
    whole_fonts: std::cell::RefCell<HashMap<u32, bool>>,
    /// How each font that type names is written ([`Writer::face_names`]).
    face_names: HashMap<FaceKey, Arc<css::FaceNames>>,
    /// The fonts only the document carries that draw the type being written.
    carried: Vec<CarriedFace>,
    /// The images written, which the ones drawn more than once share.
    images: ImageLog,
    /// The generated PNGs of gray images, keyed by source, size and baked RGB, each with whether
    /// its coverage is black and white ([`vectorcraft_doc::bilevel_coverage`]).
    colorized: HashMap<ColorizedKey, (ImageTag, bool)>,
    /// Layers being written inside one another (more than one: a sublayer).
    layer_nest: usize,
    /// The layer whose identity is being written inside a mask or filter.
    wrapped_layer: Option<NodeId>,
    /// The layers that hold saved ruler guides and have no name of their own in the file, each with the
    /// number that marks it ([`crate::import::GUIDE_LAYER`]).
    guide_marks: HashMap<NodeId, usize>,
    /// An emitted attribute name requires an encoding wider than Latin-1.
    non_latin1_names: bool,
    /// The prefix written for each namespace of other applications' attributes, by its URI
    /// ([`Writer::foreign_attrs`]): declared on the root.
    foreign_ns: BTreeMap<String, String>,
    /// Include Variable Data: the objects text variables are bound to, with the element id each
    /// was written with, once written ([`Writer::note_bound`]).
    bound: HashMap<NodeId, variables::Bound>,
    /// Include Variable Data: the type each text variable is written bound to.
    bound_type: variables::BoundType<'a>,
    /// The names of the document's spot swatches, collected once for [`Writer::note_color`].
    spot_swatches: HashSet<&'a str>,
    /// The CMYK, Lab and spot colors written as sRGB, each once ([`Writer::note_color`]).
    converted_colors: HashSet<String>,
    /// Shared source lists already reported by this export, retained while temporary art is dropped.
    noted_sources: paint::SourceInkLists,
}
