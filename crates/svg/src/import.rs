//! usvg tree → document conversion.

use craft_svg::tree::usvg;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Vec2, shapes};
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Dash, Document, FillLayer, ForeignAttribute, ImageBlob, ImageObject, Knockout, LayerColor, LineCap, LineJoin,
    MAX_SVG_SCRIPTS, Node, NodeId, NodeKind, PatternDef, SVG_EVENTS, StrokeLayer, Unit,
};

use crate::export::{KnockoutMark, Reuse};
use crate::{ImportOptions, ImportSizing, Imported, LinkPlaceholder, ReadFile, SvgError, chunks, fnv1a};
use css::XNode;
use text::TextSlots;

pub(crate) use budget::MAX_SVG_ELEMENTS;
pub(crate) use depth::xml_too_deep;
pub use depth::{DocumentType, MAX_ELEMENT_DEPTH, document_type, tag_len};
pub(crate) use files::percent_decoded;
pub use files::{MAX_DATA_URL_BYTES, MAX_NESTED_SVG_IMAGES, MAX_NESTED_SVG_READS, MAX_NESTED_SVG_TEXT};
pub(crate) use fx::{BLEND, FEATHER_STEPS, FROM_OUTLINE, GLOW_GAIN, WIDE_FEATHER_STEPS, feather_table};
pub(crate) use outlined::hashed as hashed_outlines;
pub(crate) use text::FACE;

/// Most objects each chunk of an imported SVG ([`crate::chunks`]) may expand to: a guard against `<use>`
/// and nested-image expansion bombs (#3564). In the web app the whole SVG is one chunk.
pub const MAX_NODES: usize = if cfg!(target_arch = "wasm32") { 500_000 } else { 2_000_000 };

/// Most elements an SVG of one chunk may expand to on this machine, its memory considered (#10165).
pub fn max_elements() -> usize {
    budget::max_elements() as usize
}

mod convert;
mod importer;
mod layers;
mod prepass;

pub(crate) use colors::{has_word, is_color, sheet_edits};
pub(crate) use convert::MADE_UP_ID;
pub(super) use convert::href;
use convert::{MaskFlags, aff, made_up, mask_flags};
use gradients::Gradients;
pub(super) use importer::PT_PER_IN;
use importer::SymbolMade;
pub(super) use layers::DEFAULT_FONT_SIZE;
pub(crate) use layers::{GUIDE_LAYER, SUBLAYER};
use layers::{RootUnits, apply_settings, inkscape_pages, promote_sublayers, root_layer_name, root_title, saved_settings};
pub use note_kind::is_loss;
pub(super) use prepass::Edits;
use prepass::{Extras, Label, labels, prepass, styles_room};
pub use prepass::{MAX_FOREIGN, MAX_FOREIGN_VALUE};

mod budget;
mod by_node;
#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod chunk_limits;
mod circles;
mod colors;
mod css;
mod css_transform;
mod depth;
mod files;
mod filter_budget;
mod foreign_object;
mod fx;
mod gradients;
mod linear_rgb;
mod linked_uses;
mod links;
mod nesting;
mod note_kind;
mod outlined;
mod scan;
mod server_transform;
mod symbol_units;
mod text;
mod uneven_stroke;
mod unused_symbols;
mod variables;
mod vector_effect;

#[cfg(test)]
thread_local! {
    /// The texts [`parse`] has read on this thread.
    static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The XML of `svg`.
fn parse(svg: &str) -> Result<roxmltree::Document<'_>, SvgError> {
    #[cfg(test)]
    PARSED.set(PARSED.get() + 1);
    match crate::entities::expansion_past(svg) {
        None => {}
        Some(chunks::Past::Memory) => return Err(SvgError::NoMemory),
        Some(chunks::Past::Limit) => {
            return Err(SvgError::Parse("the entities the document declares expand to too much text".into()));
        }
    }
    chunks::need_tree(svg)?;
    roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() })
        .map_err(|e| SvgError::Parse(e.to_string()))
}

/// The texts [`Source::read`] makes of an SVG: with only colors usvg reads, then with its custom
/// properties worked out.
#[derive(Default)]
struct Texts {
    colored: Option<String>,
    resolved: Option<variables::Resolved>,
}

/// An SVG's text, with what one pass over it finds, its XML, what usvg would make of it, and the
/// warnings about what it couldn't keep so far.
struct Source<'t> {
    svg: &'t str,
    scan: depth::Prescan<'t>,
    xml: roxmltree::Document<'t>,
    spent: budget::Cost,
    warnings: Vec<String>,
    /// The colors that can't be read, where there is no other.
    unread: colors::Unread,
    /// The XML as it was written, when its colors or custom properties were changed.
    written: Option<roxmltree::Document<'t>>,
}

impl<'t> Source<'t> {
    /// `svg` as it is written. One nested too deep is refused before the XML reader, which recurses,
    /// and one past [`budget`]'s limits before any style cascade. The selector tests made for one refused
    /// are added to `refused`.
    fn of(svg: &'t str, refused: &mut budget::Cost) -> Result<Self, SvgError> {
        let scan = depth::prescan(svg);
        if scan.too_deep {
            return Err(SvgError::TooDeep(depth::MAX_ELEMENT_DEPTH));
        }
        let xml = parse(svg)?;
        let (result, tests) = budget::check_spending(&xml, budget::Cost::limits(), depth::MAX_ELEMENT_DEPTH);
        let spent = result.inspect_err(|_| *refused = refused.add(tests))?;
        Ok(Source { svg, scan, xml, spent, warnings: vec![], unread: colors::Unread::default(), written: None })
    }

    /// `svg` with only colors usvg reads ([`colors::readable`]) and then with its custom properties
    /// worked out ([`variables`]), its text in `texts` when it changes. The colors come first: a
    /// declaration that can't be read doesn't count, so one before it with a `var()` does.
    fn read(svg: &'t str, texts: &'t mut Texts) -> Result<Self, SvgError> {
        Source::read_spending(svg, texts, &mut budget::Cost::default())
    }

    /// [`Source::read`], with the selector tests made for the texts refused added to `refused`.
    fn read_spending(svg: &'t str, texts: &'t mut Texts, refused: &mut budget::Cost) -> Result<Self, SvgError> {
        let Texts { colored, resolved } = texts;
        let mut source = Source::of(svg, refused)?;
        let (text, has_unread) = colors::readable(svg, &source.xml);
        *colored = text;
        match colored.as_deref().map(|text| Source::of(text, refused)) {
            Some(Ok(mut readable)) => {
                if has_unread {
                    readable.unread.find(&source.xml, &readable.xml);
                }
                source = Source { written: Some(source.xml), ..readable };
            }
            unchanged => {
                source.warnings.extend(unchanged.map(|_| colors::UNCHANGED.into()));
                if has_unread {
                    source.unread.find(&source.xml, &source.xml);
                }
            }
        }
        let mut room = styles_room();
        *resolved = variables::resolve(source.svg, &source.scan.markers, &source.xml, &mut room);
        let Some(variables::Resolved { svg, warnings, unread, .. }) = resolved else { return Ok(source) };
        Ok(match Source::of(svg, refused) {
            Ok(resolved) => {
                source.unread.extend(unread);
                source.warnings.append(warnings);
                let written = source.written.or(Some(source.xml));
                Source { warnings: source.warnings, unread: source.unread, written, ..resolved }
            }
            Err(_) => {
                source.warnings.push(variables::UNRESOLVED.into());
                source
            }
        })
    }
}

/// Whether the root width establishes point-sized SVG export provenance.
pub(crate) fn root_size_in_points(root: roxmltree::Node<'_, '_>) -> bool {
    RootUnits::of(root, ImportSizing::Legacy).unit == Unit::Points
}

pub(crate) const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// Refuse the one `feConvolveMatrix` usvg cannot handle: an `order` whose two sides overflow the
/// `order_x * order_y` u32 multiply its parser makes (`usvg-0.48.1/src/parser/filter.rs:673`, and
/// `tree/filter.rs:458` through `ConvolveMatrixData::new`). usvg parses `order` through f64 and
/// `as i32`, so a large finite value like `1066570220609` saturates to i32::MAX — positive, so it
/// passes the positivity guard — and the multiply overflows: a debug or overflow-checks build
/// panics while opening the file. A release build wraps instead, and with a one-entry
/// `kernelMatrix` the wrapped product passes usvg's length check, leaving a filter that claims a
/// 2147483647×2147483647 kernel (which VectorCraft then drops as an unsupported filter primitive,
/// so nothing reaches the document). Any order usvg can multiply — however large — keeps
/// importing exactly as before: a missing, unparseable or non-positive `order` falls back to 3,
/// and a `kernelMatrix` that fails to parse or match the order leaves the filter empty, which
/// usvg drops. The attribute read here is the one usvg reads: unprefixed (XML keeps unprefixed
/// attributes outside any namespace), on an element in the SVG namespace, with entities resolved
/// by the parse above.
fn convolve_matrices_ok(xml: &roxmltree::Document) -> Result<(), SvgError> {
    for fe in xml.descendants() {
        if !fe.has_tag_name((SVG_NS, "feConvolveMatrix")) {
            continue;
        }
        if let Some(value) = fe.attribute("order") {
            // The parse usvg does: svgtypes numbers, `as i32` (saturation included), the first
            // side defaulting the second, and both positive or both back to the 3×3 default.
            let side = |n: Option<Result<f64, svgtypes::Error>>, default: i32| n.and_then(|v| v.ok()).map(|v| v as i32).unwrap_or(default);
            let mut numbers = svgtypes::NumberListParser::from(value);
            let x = side(numbers.next(), 3);
            let y = side(numbers.next(), x);
            if x > 0 && y > 0 && (x as u32).checked_mul(y as u32).is_none() {
                return Err(SvgError::Parse(format!(
                    "a feConvolveMatrix filter's order is {x}×{y}, which overflows the kernel-size multiply usvg makes"
                )));
            }
        }
    }
    Ok(())
}

/// The SVG filters of SVG text `svg` ([`vectorcraft_effects::svg_filter::filters_of`]), read with
/// the limits on depth, entities, elements and styles that [`import`] reads documents with: up to
/// `room`, leaving out the names `taken` says.
pub(crate) fn svg_filters(svg: &str, room: usize, taken: impl Fn(&str) -> bool) -> Result<(Vec<(String, String)>, usize), SvgError> {
    chunks::reading(svg, || {
        let mut texts = Texts::default();
        let Source { svg, xml, .. } = Source::read(svg, &mut texts)?;
        if depth::height(&xml, depth::MAX_ELEMENT_DEPTH).is_none() {
            return Err(SvgError::TooDeep(depth::MAX_ELEMENT_DEPTH));
        }
        Ok(vectorcraft_effects::svg_filter::filters_of(&xml, svg, room, taken))
    })
}

/// The document SVG text `svg` holds, read with `opts`, and the warnings about what it couldn't keep.
pub(crate) fn import(svg: &str, opts: &ImportOptions, max_nodes: usize) -> Result<(Document, Vec<String>), SvgError> {
    import_finding(svg, opts, max_nodes, &HashSet::new(), ImportSizing::Legacy).map(|r| (r.document, r.warnings))
}

/// How deep `read`, the XML of the text usvg reads, nests, up to `most`: `height`, that of the SVG as
/// it came, unless the text `differs` from it. The prepass writes links in `style` attributes that the SVG
/// has in rules usvg drops, and a link can lead to another element once the ids in a text are gone.
fn height_as_read(read: &roxmltree::Document, differs: bool, height: usize, most: usize) -> Result<usize, SvgError> {
    if !differs {
        return Ok(height);
    }
    depth::height(read, most).ok_or(SvgError::TooDeep(depth::MAX_ELEMENT_DEPTH))
}

/// [`import`], also finding the object made of each element whose id `wanted` lists (the first
/// object named after it), by element id, and the placeholders of the linked images not read. The
/// art of other files comes in with it when the SVG can be imported with it ([`linked_uses`]). The limits
/// hold for each chunk of `svg` and the files it links to ([`chunks`]), and so does `max_nodes`.
pub(crate) fn import_finding(
    svg: &str,
    opts: &ImportOptions,
    max_nodes: usize,
    wanted: &HashSet<String>,
    sizing: ImportSizing,
) -> Result<Imported, SvgError> {
    let own = opts.file.map(files::identity);
    let with_art = chunks::reading_file(svg, own.clone(), || {
        with_linked_files(opts, |opts| {
            let attempt = |before: linked_uses::Before, joined: &str| import_after(before, joined, opts, max_nodes, wanted, sizing).ok();
            linked_uses::imported(svg, opts, max_nodes, attempt).ok_or(())
        })
    });
    if let Ok(imported) = with_art {
        return Ok(imported);
    }
    // The files whose art doesn't come in add no chunks.
    chunks::reading_file(svg, own, || {
        with_linked_files(opts, |opts| import_after(linked_uses::Before::of(svg, opts), svg, opts, max_nodes, wanted, sizing))
    })
}

/// What one import made, with what tells whether a second one has lost something of it ([`with_linked_files`]).
struct Made {
    imported: Imported,
    /// How many elements of other files it shows.
    shown: usize,
    /// How many times each image came in ([`files::Files::came_in`]).
    images: HashMap<u64, usize>,
}

impl Made {
    /// Does `second` show fewer elements of other files, more placeholders or an image fewer times?
    fn has_more_than(&self, second: &Self) -> bool {
        second.shown < self.shown
            || second.imported.placeholders.len() > self.imported.placeholders.len()
            || self.images.iter().any(|(image, count)| second.images.get(image).is_none_or(|second| second < count))
    }
}

/// [`chunks::with_room_of_files`] for `import`, which reads the linked files with the options it is given. A second
/// result stands only when each linked file read before could be read again, it shows no fewer elements of other
/// files, has every image and no more placeholders than the first, and there was the memory for the images and
/// filters that the first has, none of them nested too deep.
fn with_linked_files<E>(opts: &ImportOptions, import: impl Fn(&ImportOptions) -> Result<Made, E>) -> Result<Imported, E> {
    let (known, is_gone) = (Mutex::new(HashSet::new()), AtomicBool::new(false));
    let read = |path: &str| {
        let file = opts.read.and_then(|read| read(path));
        // One larger than the caller reads comes without bytes.
        let is_read = file.as_ref().is_some_and(|(bytes, link)| !bytes.is_empty() || link.size.is_none_or(|size| size == 0));
        if let Ok(mut known) = known.lock() {
            if is_read {
                known.insert(path.to_string());
            } else if known.contains(path) {
                is_gone.store(true, Ordering::Relaxed);
            }
        }
        file
    };
    let noting: ReadFile = &read;
    let opts = ImportOptions { folder: opts.folder, file: opts.file, read: opts.read.map(|_| noting) };
    let losses = [files::NO_MEMORY.to_string(), files::too_deep(), filter_budget::Past::Memory.warning()];
    let has_lost = |first: &Made, second: &Made| {
        let is_new = |note: &String| second.imported.warnings.contains(note) && !first.imported.warnings.contains(note);
        is_gone.load(Ordering::Relaxed) || first.has_more_than(second) || losses.iter().any(is_new)
    };
    chunks::with_room_of_files(|| import(&opts), has_lost).map(|made| made.imported)
}

/// [`import_finding`] of SVG text `svg`, whose links to art in other files aren't read: `before` is what
/// reading those found.
fn import_after(
    before: linked_uses::Before,
    svg: &str,
    opts: &ImportOptions,
    max_nodes: usize,
    wanted: &HashSet<String>,
    sizing: ImportSizing,
) -> Result<Made, SvgError> {
    // Before anything reads the tree: the XML reader, usvg, and what is made of its tree, all by
    // recursion.
    let too_deep = || SvgError::TooDeep(depth::MAX_ELEMENT_DEPTH);
    // Before `depth::height` matches the style sheets' rules, and the style cascade of the prepass,
    // which keeps the declarations of each element it reads; measured again below on the text usvg
    // reads when that differs.
    let mut texts = Texts::default();
    let Source { svg, scan, xml, spent, mut warnings, mut unread, written } = Source::read(svg, &mut texts)?;
    let found_before: Vec<String> = before.warnings.into_iter().filter(|w| !warnings.contains(w)).collect();
    warnings.extend(found_before);
    unread.extend(&before.unread);
    let Some(height) = depth::height(&xml, depth::MAX_ELEMENT_DEPTH) else {
        return Err(too_deep());
    };
    // The hash leaves the metadata out, but a style sheet in it, which export never writes, applies.
    let styled = |m: roxmltree::Node| m.tag_name().name() == "metadata" && m.descendants().any(|n| n.tag_name().name() == "style");
    let original = written.as_ref().unwrap_or(&xml);
    let intact = crate::export::knockouts_intact(original) && !original.descendants().any(styled);
    let moves = budget::moves(original);
    let (svg, found) = prepass(svg, &scan.markers, &xml, opts, before.read, intact, depth::MAX_ELEMENT_DEPTH - height)?;
    // In the XML as written: the prepass's edits show the undisplayed objects, and HTML may be painted
    // with a custom property.
    let foreign = foreign_object::note(written.as_ref().unwrap_or(&xml)).or(before.foreign);
    let rewritten = matches!(svg, Cow::Owned(_));
    // The prepass's edits are in the text: the XML is read again only when it made any.
    let xml = match &svg {
        Cow::Borrowed(_) => xml,
        Cow::Owned(edited) => parse(edited)?,
    };
    // Before usvg sees the XML: its parser overflows a hostile feConvolveMatrix's order
    // (`convolve_matrices_ok` below), and there is no panic guard to fall back on.
    convolve_matrices_ok(&xml)?;
    let svg = svg.as_ref();
    let units = RootUnits::of(xml.root_element(), sizing);
    let root_name = root_layer_name(xml.root_element());
    warnings.extend(found.warnings);
    warnings.extend(foreign);
    let text_xml = found.text_source.as_deref().map(parse).transpose()?;
    let (src, slots) = text::prepare(svg, &xml, text_xml.as_ref(), units.dpi, &mut warnings);
    let prepared = match &src {
        Cow::Borrowed(_) => None,
        Cow::Owned(prepared) => Some(parse(prepared)?),
    };
    // Before usvg copies what `<use>`s show and the style values of each copy: the text usvg reads.
    let read = prepared.as_ref().unwrap_or(&xml);
    let spent = if rewritten || prepared.is_some() { budget::check(read, budget::Cost::limits(), usize::MAX)? } else { spent };
    // Found in this text, where each element has the id usvg gives it: a made-up one, or that of the
    // `<text>` it stands for.
    let mut circles_opened = Edits::default();
    // Before usvg converts them by recursion, each as many times as the SVG makes it.
    let reuse = circles::measure(read);
    if let Err(lost) = &reuse
        && links::open_circles(&src, read, lost, &mut circles_opened)
    {
        warnings.push(links::OPENED.into());
    }
    let src = circles_opened.apply(&src);
    let opened = match &src {
        Cow::Borrowed(_) => None,
        Cow::Owned(opened) => Some(parse(opened)?),
    };
    let (read, spent, reuse) = match &opened {
        Some(opened) => {
            let spent = budget::check(opened, budget::Cost::limits(), usize::MAX)?;
            (opened, spent, circles::measure(opened))
        }
        None => (read, spent, reuse),
    };
    let spent = spent.add(budget::moves_left_out(moves, read));
    let reuse = reuse.map_err(|_| SvgError::EndlessLinks)?;
    let once = circles::Usage::ONCE;
    let spent = spent.add(reuse.cost(spent.elements, once)).conversions_within(vectorcraft_render::installed_memory())?;
    let files = found.files;
    files.note_outside(read.input_text(), None, reuse.outside);
    files.note_stretching(read);
    files.spent_by_svg(spent, reuse.into_images(once));
    let height = height_as_read(read, rewritten | (src != svg), height, depth::MAX_ELEMENT_DEPTH)?;
    // usvg reads the text into an XML tree of its own beside the one here.
    chunks::need_tree(&src)?;
    let tree = {
        let opt = usvg::Options {
            dpi: units.dpi as f32,
            font_size: DEFAULT_FONT_SIZE as f32,
            image_href_resolver: files.resolver(height),
            max_elements: budget::usvg_elements(),
            max_style_parts: budget::max_style_parts(),
            ..usvg::Options::default()
        };
        usvg::Tree::from_str(&src, &opt).map_err(|e| SvgError::Parse(e.to_string()))?
    };
    if let Some(err) = files.refused() {
        return Err(err);
    }
    let (width, height) = units.size(xml.root_element(), tree.size());
    let k = units.k;
    let mut doc = Document::new(width * k, height * k);
    doc.units = units.unit;
    doc.svg_size_in_points = units.unit == Unit::Points;
    // The file's own title, when it gives one, is the document's File Info title; the document's
    // name stays what `Document::new` gave it, for the caller to name after the file.
    doc.metadata.title = root_title(xml.root_element());
    warnings.extend(unused_symbols::note(&xml));
    let mut im = Importer {
        doc,
        warnings,
        mask_flags: mask_flags(&xml, intact),
        links: found.links,
        slots,
        patterns: HashMap::new(),
        gradients: files.gradients(&xml, &tree),
        labels: labels(&xml),
        hidden: found.hidden,
        uses: found.uses,
        symbols: HashMap::new(),
        symbol_names: HashMap::new(),
        symbol_suffixes: HashMap::new(),
        pattern_names: HashSet::new(),
        pattern_suffixes: HashMap::new(),
        filter_metadata: Arc::new(fx::filter_metadata(&xml, &scan.markers)),
        filter_sources: fx::sources(&xml, &scan.markers, |h| files.data_href(h)),
        filter_budget: filter_budget::FilterBudget::default(),
        files,
        image_keys: HashMap::new(),
        hidden_images: BTreeMap::new(),
        non_scaling: found.non_scaling,
        non_scaling_lost: found.non_scaling_lost,
        uneven: uneven_stroke::Uneven::default(),
        data: found.data,
        events: found.events,
        foreign: found.foreign,
        sublayers: found.sublayers,
        empty_layer_clip: found.empty_layer_clip,
        sublayer_groups: HashSet::new(),
        guide_layers: HashSet::new(),
        guide_marks: found.guide_marks,
        marked_layers: HashMap::new(),
        filter_wrappers: HashSet::new(),
        imported_filters: HashSet::new(),
        knockouts: found.knockouts,
        ellipses: found.ellipses,
        mixing: found.mixing,
        unpainted: found.unpainted,
        blending: HashMap::new(),
        screen: k,
        converted_nodes: 1,
        // Counted here, with the linked files read.
        max_nodes: chunks::count(max_nodes),
        error: None,
        nested_svg_images: 0,
        checked: 0,
        discovering: false,
        in_mask: None,
        wanted: wanted.clone(),
        found: HashMap::new(),
    };
    im.doc.svg_scripts = found.scripts;
    im.note_files(unread);

    // usvg wraps everything in an id-less group carrying the viewBox transform when needed.
    let mut top = tree.root();
    let mut base = Affine::scale(k) * aff(top.transform());
    // Root metadata uses the root element's mapping, independently of any child art group.
    let needs_mapping = layers::settings_element(&xml).is_some_and(|s| s.children().any(|n| n.has_tag_name((crate::EDITING_NS, "guide"))))
        || xml.descendants().any(|n| n.has_tag_name((layers::INKSCAPE, "page")));
    let user = if needs_mapping { Affine::scale(k) * layers::root_mapping(&xml, &tree, sizing)? } else { Affine::IDENTITY };
    if let Some(g) = im.wrapper(top.children()) {
        base *= aff(g.transform());
        top = g;
    }
    if let Some(boards) = inkscape_pages(&xml, user) {
        im.doc.artboards = boards;
        im.doc.recenter_canvas();
    }
    // The units and guides Preserve Editing kept, in the root's user space (applied once layers
    // exist).
    let settings = saved_settings(&xml, user, &mut im.warnings);

    // Top-level `<g>` elements with an id or our export's layer mark become layers, named from their
    // labels (`data-name`…) else their ids, or numbered; otherwise all art goes into "Layer 1". A clip
    // path on one (as on an Inkscape layer, or our clipping layers) makes it a clipping layer. Top-level
    // text joins the layer below it (the first layer if none is). An image our export shares and a text
    // can be drawn by a `<use>`, which usvg makes a group too, but those are objects as an `<image>` and a
    // `<text>` are. The root's `background-color` is no art of a layer: it gets a layer of its own, the lowest.
    let (shared_images, text_uses) = (found.shared_images, found.text_uses);
    let eligible = |im: &Importer, g: &usvg::Group| {
        let shows_object = shared_images.contains(g.id()) || text_uses.contains(g.id());
        !im.links.contains_key(g.id()) && !im.uses.contains_key(g.id()) && !shows_object && im.text_slot(g).is_none()
    };
    let is_layer = |im: &Importer, c: &usvg::Node| matches!(c, usvg::Node::Group(g) if eligible(im, g) && im.reads_as_layer(g).is_some_and(|layer| eligible(im, layer)));
    // Joins a layer too: a hidden nested `<svg>` or `<switch>`.
    let hidden_wraps = found.hidden_wraps;
    let is_text = |im: &Importer, g: &usvg::Group| im.text_slot(g).is_some() || text_uses.contains(g.id());
    let joins = |im: &Importer, c: &usvg::Node| matches!(c, usvg::Node::Group(g) if is_text(im, g) || hidden_wraps.contains(g.id()));
    // Loose art must stay outside a layer's opacity, blend mode, mask and effects.
    let fades = |im: &Importer, c: &usvg::Node| matches!(c, usvg::Node::Group(g) if !im.only_clips(g) || im.reads_as_layer(g).is_some_and(|layer| !std::ptr::eq(layer, &**g)));
    let layer_mode = |im: &Importer, art: &[usvg::Node]| {
        let loose = art.iter().any(|c| !is_layer(im, c));
        art.iter().any(|c| is_layer(im, c)) && art.iter().all(|c| if is_layer(im, c) { !loose || !fades(im, c) } else { joins(im, c) })
    };
    let (background, art) = layers::root_background(&xml, top)?;
    let page = base;
    // The layers may sit in more wrappers (a transform on all the art, a `<switch>`'s group).
    let (art, base) = im.unwrapped(art, base, background, layer_mode);
    // Reserve destinations in the same depth-first layer order used by attachment. A
    // later empty namesake has no destination role and must not consume the node budget.
    if let Some((_, guides)) = &settings {
        im.reserve_guide_marks(guides.iter().filter_map(|g| g.layer_mark.as_deref()).collect());
        let mut names: HashSet<&str> = guides.iter().filter_map(|g| g.layer.as_deref()).collect();
        let layers = layer_mode(&im, art);
        im.discover_filter_wrappers(art, base, &names, |im, c| layers && is_layer(im, c))?;
        // Prefer layers that survive the first depth normalization. If every match is
        // too deep, retain the first one so normalization still reports that branch.
        for max_depth in [vectorcraft_doc::MAX_DEPTH, usize::MAX] {
            if names.is_empty() {
                break;
            }
            if layers {
                layers::retain_top_guide_layers(&mut im, art, &mut names, max_depth, is_layer);
            } else {
                names.remove(root_name.as_deref().unwrap_or("Layer 1"));
                im.retain_guide_layers(top, &mut names, 1, max_depth);
            }
        }
    }
    let background_layer = if layer_mode(&im, art) {
        im.doc.layers.clear();
        let mut names = layers::layer_names(&im, art, is_layer).into_iter();
        let mut loose = vec![];
        for c in art {
            let usvg::Node::Group(g) = c else { continue };
            if !is_layer(&im, c) {
                let n: Vec<_> = im.node(c, base).map(Arc::new).into_iter().collect();
                match im.doc.layers.pop() {
                    Some(mut l) => {
                        im.add_unclipped(Arc::make_mut(&mut l), usize::MAX, n);
                        im.doc.layers.push(l);
                    }
                    None => loose.extend(n),
                }
                continue;
            }
            let Some(mut l) = layers::top_layer(&mut im, c, g, base, names.next().unwrap_or_default()) else {
                return Err(im.error.unwrap_or(SvgError::TooLarge(im.max_nodes)));
            };
            im.add_unclipped(&mut l, 0, std::mem::take(&mut loose));
            im.doc.layers.push(Arc::new(l));
        }
        let guides = settings.as_ref().map_or(&[][..], |(_, guides)| guides);
        let background = layers::add_background(&mut im, background, page, guides);
        if let Some(err) = im.error.clone() {
            return Err(err);
        }
        background
    } else {
        // An export of a one-layer document names the layer on the root element, its art (groups
        // among it) loose inside: the one layer takes that name. The elements of a page knockout
        // group are in a group of their own, never loose.
        let children = im.children(top, base);
        if let Some(err) = im.error.clone() {
            return Err(err);
        }
        if let Some(l) = im.doc.layers.first_mut() {
            let l = Arc::make_mut(l);
            if let Some(ch) = l.children_mut() {
                *ch = children;
            }
            let id = root_name.as_ref().and(layers::root_layer_id(xml.root_element())).unwrap_or_default();
            if root_name.is_some() {
                l.name = root_name;
            }
            Importer::keep_imported_id(id, im.labels.get(id), l);
        }
        None
    };
    im.check_hidden_images();
    if let Some(err) = im.error {
        return Err(err);
    }
    let size = im.doc.artboards.first().map_or(f64::INFINITY, |board| board.rect.width().max(board.rect.height()));
    im.warnings.extend(im.uneven.warning(size));
    if !im.sublayer_groups.is_empty() {
        for l in &mut im.doc.layers {
            promote_sublayers(Arc::make_mut(l), &im.sublayer_groups);
        }
    }
    im.doc.limit_depth_noting(&mut im.warnings);
    // Apply after depth limiting so every referenced layer belongs to the retained document.
    if let Some(settings) = settings {
        let extra = settings.1.len().saturating_add(usize::from(!settings.1.is_empty() && im.doc.default_layer().is_none()));
        if extra > im.max_nodes.saturating_sub(im.converted_nodes) {
            return Err(SvgError::TooLarge(im.max_nodes));
        }
        apply_settings(&mut im.doc, settings, background_layer, &im.marked_layers);
        // A retained layer can sit at MAX_DEPTH: its newly attached guides add another
        // level. Merge that branch with the same policy used for imported artwork.
        im.doc.limit_depth_noting(&mut im.warnings);
    }
    // Depth normalization can remove named containers, including a guide destination.
    // Index the final tree once so findings never refer to objects that no longer exist.
    if !im.found.is_empty() {
        let mut retained = HashSet::new();
        im.doc.walk(|n| {
            retained.insert(n.id);
        });
        im.found.retain(|_, id| retained.contains(id));
    }
    im.warnings.extend(files::embedded_note(&fx::files_in(&im.doc, &im.filter_sources)));
    let placeholders = placeholders(&im.doc, std::mem::take(&mut im.files.placeholders));
    // Every import test checks this for the warnings it gets.
    debug_assert!(im.warnings.iter().all(|w| note_kind::loses(w).is_some()), "a warning without a row in note_kind.rs: {:?}", im.warnings);
    let images = im.files.came_in();
    Ok(Made { imported: Imported { document: im.doc, warnings: im.warnings, found: im.found, placeholders }, shown: before.shown, images })
}

/// The placeholders `doc` shows, of those `made` (each one's warning and the path its link keeps).
/// One whose image isn't in the document (it isn't displayed) is left out.
fn placeholders(doc: &Document, made: Vec<(String, String)>) -> Vec<LinkPlaceholder> {
    if made.is_empty() {
        return vec![];
    }
    let mut keys: HashMap<&str, &str> = HashMap::new();
    doc.visit_images(|_, image| {
        if let Some(link) = &image.link
            && doc.images.get(&image.key).is_some_and(ImageBlob::is_proxy)
        {
            keys.insert(&link.path, &image.key);
        }
    });
    made.into_iter().filter_map(|(warning, path)| Some(LinkPlaceholder { key: keys.get(path.as_str())?.to_string(), warning })).collect()
}

struct Importer {
    doc: Document,
    warnings: Vec<String>,
    /// What our export recorded on its masks, by mask id (see [`mask_flags`]).
    mask_flags: HashMap<String, MaskFlags>,
    /// The URL of each `<a href>`'s group, by its id or that of the clip path or mask that marks it ([`prepass`]).
    links: HashMap<String, String>,
    /// Texts read from the XML, by placeholder ([`text`]).
    slots: TextSlots,
    /// Pattern swatch made for each usvg pattern: `None` for one without any art, which isn't read
    /// again either.
    patterns: HashMap<usize, Option<String>>,
    /// What the file says about its gradients that usvg leaves out.
    gradients: Arc<Gradients>,
    /// Object names by element id (see [`labels`]).
    labels: HashMap<String, Label>,
    /// Ids of the undisplayed objects shown for usvg ([`prepass`]).
    hidden: HashSet<String>,
    /// The `<symbol>` id each `<use>` of a symbol shows, by the `<use>`'s id ([`prepass`]).
    uses: HashMap<String, String>,
    /// The symbols made so far, by `<symbol>` id.
    symbols: HashMap<String, SymbolMade>,
    /// The names of the symbols made so far, each with its index in the document's symbols.
    symbol_names: HashMap<String, usize>,
    /// The names of the patterns made so far.
    pattern_names: HashSet<String>,
    /// Where the suffixes of each symbol and pattern name base go on from (`unique_name`).
    symbol_suffixes: HashMap<String, usize>,
    pattern_suffixes: HashMap<String, usize>,
    /// What our export recorded on the filters ([`fx::filter_metadata`]).
    filter_metadata: Arc<fx::RecordedFilters>,
    /// Each `<filter>` element as written, by id ([`fx::sources`]).
    filter_sources: HashMap<String, fx::Source>,
    /// What the filters that the objects made so far keep hold.
    filter_budget: filter_budget::FilterBudget,
    /// The files `<image>` elements link to.
    files: files::Files,
    /// The image key of each raster image usvg got, by the address of its bytes, with the bytes
    /// held so that the address isn't given to other bytes during the import.
    image_keys: HashMap<usize, (Arc<Vec<u8>>, String)>,
    /// The raster images with `visibility="hidden"` and those that filters kept as effects hold, by image
    /// key, with their pixel sizes. They are not imported as images, but their pixels are checked
    /// ([`Importer::check_hidden_images`]).
    hidden_images: BTreeMap<String, (ImageBlob, (u32, u32))>,
    /// Ids of the shapes whose strokes don't scale ([`vector_effect`]).
    non_scaling: HashSet<String>,
    /// Ids of the shapes that ask for a non-scaling stroke and can't always keep it, with an empty
    /// one for their copies, which nothing tells from other copies ([`vector_effect::find`]).
    non_scaling_lost: HashSet<String>,
    /// The strokes that came in with the mean width of an uneven scale.
    uneven: uneven_stroke::Uneven,
    /// The `data-*` attributes of elements, by id ([`user_data`]).
    data: HashMap<String, Extras>,
    /// The event attributes of elements, by id ([`user_events`]).
    events: HashMap<String, Vec<(String, String)>>,
    /// The attributes of elements in other applications' namespaces, by id ([`foreign`]).
    foreign: HashMap<String, Vec<ForeignAttribute>>,
    /// Ids of the `<g>` elements marked as layers ([`marked_layer`]).
    sublayers: HashSet<String>,
    /// The groups made of them, made sublayers where they sit in a layer ([`promote_sublayers`]).
    sublayer_groups: HashSet<NodeId>,
    /// First marked destinations for retained settings guides, even when empty.
    guide_layers: HashSet<String>,
    /// The clip path that keeps layers in the tree while clipping away all their art.
    empty_layer_clip: Option<String>,
    /// The numbers of the layers that saved guides name by number ([`GUIDE_LAYER`]), by element id.
    guide_marks: HashMap<String, String>,
    /// The layers made of those, by number.
    marked_layers: HashMap<String, NodeId>,
    /// Groups whose imported filter prevents the inner art from becoming a direct child, by address in the usvg tree.
    filter_wrappers: HashSet<usize>,
    /// Groups whose filters produced effects during guide discovery, by address in the usvg tree.
    imported_filters: HashSet<usize>,
    /// The marks on the `<g>` elements of knockout groups, by the id of the element or of the mask
    /// that stands for the mark ([`prepass`]).
    knockouts: HashMap<String, KnockoutMark>,
    /// Ids of the `<circle>` and `<ellipse>` elements ([`prepass`]).
    ellipses: HashSet<String>,
    /// Ids of the clip paths of the groups our export marked as not isolated ([`prepass`]).
    mixing: HashSet<String>,
    /// Ids of the open paths our export marked as unpainted ([`prepass`]).
    unpainted: HashSet<String>,
    /// Whether something in a group blends with the art below the group, unless it is isolated, by
    /// address in the usvg tree ([`Importer::blends`]).
    blending: HashMap<usize, bool>,
    /// Points per screen pixel (the root's user unit before its `viewBox`): what a non-scaling
    /// stroke's width is measured in.
    screen: f64,
    /// How many objects were converted so far.
    converted_nodes: usize,
    /// Most objects the document may expand to.
    max_nodes: usize,
    /// An error encountered while converting objects (e.g. [`SvgError::TooLarge`]).
    error: Option<SvgError>,
    /// How many nested SVG images were converted so far.
    nested_svg_images: usize,
    /// The bytes the images whose pixels were read to check them take as RGBA, all together
    /// ([`Importer::with_pixels_checked`]).
    checked: u64,
    /// Whether conversion is only finding filter wrappers ([`Importer::discover_filter_wrappers`]).
    discovering: bool,
    /// The kind of the mask whose art is being converted.
    in_mask: Option<usvg::MaskType>,
    /// The element ids whose objects [`import_finding`] looks for.
    wanted: HashSet<String>,
    /// The object made of each element `wanted` lists, by its id.
    found: HashMap<String, NodeId>,
}

/// Whether a root dimension selects physical sizing in the legacy importer too.
pub(crate) fn physical_root_size(root: XNode) -> bool {
    RootUnits::of(root, ImportSizing::Legacy).k != 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many texts an import of an SVG with `body` in it reads as XML.
    fn parsed(body: &str) -> usize {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"#);
        PARSED.set(0);
        import(&svg, &ImportOptions::default(), MAX_NODES).unwrap();
        PARSED.get()
    }

    /// The ellipse is given an id, which makes one more text.
    #[test]
    fn the_text_with_the_edits_is_read_as_xml_once() {
        assert_eq!(parsed(r#"<ellipse rx="3" ry="2"/>"#), parsed(r#"<rect width="3" height="2"/>"#) + 1);
    }

    /// The second gradient of the image is given the transform of the first, which makes one more text.
    #[test]
    fn the_text_of_an_image_with_the_edits_is_read_as_xml_once() {
        let image = |transform: &str| {
            let stop = "<stop stop-color='red'/>";
            let first = format!("<linearGradient id='a'{transform}>{stop}</linearGradient>");
            let art = format!("{first}<linearGradient id='b' href='#a'/><rect width='5' height='5' fill='url(#b)'/>");
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='5' height='5'>{art}</svg>");
            let url = svg.replace('#', "%23").replace('<', "%3C");
            parsed(&format!(r#"<image width="5" height="5" href="data:image/svg+xml,{url}"/>"#))
        };
        assert_eq!(image(" gradientTransform='scale(2)'"), image("") + 1);
    }
}
