//! The document resources copied objects use, and adding them to the document they're pasted into.
//!
//! Objects refer to resources by name (image blobs, symbols, patterns, swatches, character and
//! paragraph styles, brushes, graph designs) and to graphic styles by id. Copy follows those
//! references, also through the symbols, patterns, styles, brush art and graph design art it finds,
//! and keeps what they lead to.
//!
//! Pasting matches each resource by name: an identical one in the document is used, a missing one
//! is added, and a different one of the same name is added under a free name, which the pasted
//! objects follow. Global and spot swatches are the exception: for a name the document gives
//! another colour the caller picks Merge (the objects take the document's swatch) or Add (the
//! pasted swatch comes in renamed), the Swatch Conflict dialog's question. Colours linked to a
//! swatch then show it as the document does: its colour at their tint, and a Lab spot colour as
//! the document's Spot Colors option says. Composite fonts come with the type that names them, and
//! a family that means another font in the document comes in under another name ([`plan_import`]).
//! Pasting back into the document the objects came from uses its resources as they are now.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Bound;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_brush::Brush;
use vectorcraft_color::swatch::{InkColor, REGISTRATION, registration};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::inks::MixedStops;
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::random_transform::settled_to_compare;
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::text::{KINSOKU_NAME_MAX, KINSOKU_SETS_MAX};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ArtTrees, ChangedMasks, ColorMode, CompositeFont, Document, Effect, GraphDesign, GraphSpec, GraphicStyle, ImageBlob,
    Kinsoku, KinsokuSet, Node, NodeKind, PatternDef, Symbol, TextObject, TextStyleDef, VariantLookup, name_template_sources_in,
    name_template_sources_in_with, name_template_sources_with, same_art_exactly, with_settled_symbol_sets,
};
use vectorcraft_flatten::loops::components;
pub use vectorcraft_flatten::names::SymbolOptions;
use vectorcraft_flatten::names::{could_be_legacy_plate_prefix, has_swatch_source_tag};
pub(in crate::cmd) use vectorcraft_flatten::names::{numbered_swatch_copy, numbered_swatch_name};
use vectorcraft_render::effects::addons::duotone::DUOTONE;

use super::super::compositefonts::{CompositeImport, node_families, plan_import};
use super::super::inline::symbols_sized;
use super::super::place::document::PastedFolders;
use super::super::repeater::WrappedMasks;
use super::super::textstyles::{PlainType, same_def};
use super::super::textwrap::{AddedWrap, WrapRefreshBudget};
use super::super::typecmd::{inline_sizes, refresh_bounds, refresh_bounds_but_inline, refresh_bounds_in_with, same_once_fitted, without_fit};

use super::super::patterncmds::add_pattern;
use super::super::{EngineError, Result, Session, bad, unique_name};
use super::Clipboard;
use crate::session::{each_text_in_trees, remeasure_trees};

mod cut_out;

pub(in crate::cmd) use cut_out::cut_to_layers;

/// A resource kind objects refer to (graphic styles by id, the others by name).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Res {
    Image,
    Symbol,
    Pattern,
    Swatch,
    CharStyle,
    ParaStyle,
    Brush,
    GraphicStyle,
    GraphDesign,
}

impl Res {
    fn id(self) -> &'static str {
        match self {
            Res::Image => "image",
            Res::Symbol => "symbol",
            Res::Pattern => "pattern",
            Res::Swatch => "swatch",
            Res::CharStyle => "charStyle",
            Res::ParaStyle => "paraStyle",
            Res::Brush => "brush",
            Res::GraphicStyle => "graphicStyle",
            Res::GraphDesign => "graphDesign",
        }
    }
}

/// A reference from art to a resource.
enum Ref<'a> {
    Name(Res, &'a str),
    /// Text in a plug-in effect setting.
    Setting(&'a str),
    /// The art of a plug-in effect that paints, which can name any swatch or pattern of the document.
    PaintedOutput,
    ImagePlates(&'a str, &'a vectorcraft_doc::LinkInfo),
    /// A colour linked to a swatch, at a tint.
    Swatch(&'a str, f32),
    /// A link to the graphic style with this id.
    Style(u32),
    /// The font family of type, graph labels or a text style.
    Family(&'a str),
    /// The font family a dimension draws its label in.
    DimensionFamily(&'a str),
    /// A brush of the file placed under a key: the key, then the brush's name in that file.
    PlacedBrush(&'a str, &'a str),
    /// A placed document's object, and the key its file is held under.
    Placed(&'a Node, &'a str),
}

type Visit<'v> = &'v mut dyn FnMut(Ref<'_>);

fn paint_refs(p: &Paint, f: Visit) {
    match p {
        Paint::Solid { swatch: Some(s), tint, .. } => f(Ref::Swatch(s, *tint)),
        Paint::Gradient(g) => {
            // The gradient swatch it was applied from, and its stops' links.
            if let Some(s) = &g.swatch {
                f(Ref::Name(Res::Swatch, s));
            }
            g.gradient.stops.iter().filter_map(|st| Some((st.swatch.as_deref()?, st.tint))).for_each(|(s, t)| f(Ref::Swatch(s, t)));
        }
        Paint::Pattern { pattern, .. } => f(Ref::Name(Res::Pattern, pattern)),
        _ => {}
    }
}

fn appearance_refs(a: &Appearance, f: Visit) {
    for key in a.material_texture_keys() {
        f(Ref::Name(Res::Image, key));
    }
    // The graphics mapped onto the faces of its 3D effects name symbols.
    for s in vectorcraft_render::effects::appearance_graphic_symbols(a) {
        f(Ref::Name(Res::Symbol, &s));
    }
    let effects = a.effects.iter().chain(a.items.iter().flat_map(AppearanceItem::effects));
    // Duotone tones name swatches.
    for tone in effects.clone().filter(|e| e.id == DUOTONE).filter_map(|e| e.params.get("tones")?.as_array()).flatten() {
        if let Some(name) = tone.get("swatch").and_then(Value::as_str) {
            f(Ref::Name(Res::Swatch, name));
        }
    }
    // Plug-in settings and what a plug-in paints can name swatches and patterns.
    if effects.clone().filter_map(|e| vectorcraft_plugins::effect::plugin_id(&e.id)).any(vectorcraft_plugins::effect::paints_output) {
        f(Ref::PaintedOutput);
    }
    let mut settings: Vec<_> = effects.filter(|e| e.id.starts_with(vectorcraft_plugins::PREFIX)).map(|e| &e.params).collect();
    while let Some(value) = settings.pop() {
        match value {
            Value::String(text) => f(Ref::Setting(text)),
            Value::Array(items) => settings.extend(items),
            Value::Object(fields) => settings.extend(fields.values()),
            _ => {}
        }
    }
    for it in &a.items {
        paint_refs(it.paint(), f);
        if let AppearanceItem::Stroke(l) = it
            && let Some(b) = &l.brush
        {
            f(match &l.brush_placement {
                Some(key) => Ref::PlacedBrush(key, b),
                None => Ref::Name(Res::Brush, b),
            });
        }
    }
}

/// The paints a character or paragraph style can set (by their serialized names).
const STYLE_PAINTS: [&str; 2] = ["fill", "stroke"];

fn style_paint(attrs: &Map<String, Value>, key: &str) -> Option<Paint> {
    serde_json::from_value(attrs.get(key)?.clone()).ok()
}

fn attrs_refs(attrs: &Map<String, Value>, f: Visit) {
    for p in STYLE_PAINTS.iter().filter_map(|k| style_paint(attrs, k)) {
        paint_refs(&p, f);
    }
    if let Some(Value::String(family)) = attrs.get(STYLE_FAMILY) {
        f(Ref::Family(family));
    }
}

/// Take the family of `plain` and the default family, which graph labels have, out of the type of `n`
/// and its children (`out`), or put them back: type that Paste without Formatting reset is set in the
/// families of the document it is pasted into, whatever those names are where it was copied. The art
/// of symbols, patterns and opacity masks is not reset, and keeps its families.
fn swap_reset_family(n: &mut Node, plain: &PlainType, out: bool) {
    let default = vectorcraft_doc::CharStyle::default().font_family;
    // No font has either placeholder as its name.
    let swaps = [(default.as_str(), ""), (plain.font_family(), "\u{1}")].map(|(name, hidden)| if out { (name, hidden) } else { (hidden, name) });
    node_families(n, &mut |family| {
        if let Some((_, to)) = swaps.iter().find(|(from, _)| family.as_str() == *from) {
            *family = (*to).to_string();
        }
    });
    for child in n.children_mut().into_iter().flatten() {
        swap_reset_family(Arc::make_mut(child), plain, out);
    }
}

/// The attribute a character or paragraph style names its font family in.
const STYLE_FAMILY: &str = "font_family";

/// The appearances `n` keeps: its own, that of its type path, and those a Shaper group gives its faces and
/// edges, also the ones that are hidden now and can reappear.
fn node_looks(n: &Node) -> impl Iterator<Item = &Appearance> {
    let type_path = if let NodeKind::Text(t) = &n.kind { t.type_path_paint.as_deref() } else { None };
    let shaper = n.extras().shaper.iter().flat_map(|spec| spec.piece_looks());
    std::iter::once(&*n.appearance).chain(type_path).chain(shaper)
}

/// Every reference in the subtree of `n` (opacity-mask art included).
fn node_refs(n: &Node, f: Visit) {
    n.walk(&mut |m| {
        node_looks(m).for_each(|ap| appearance_refs(ap, f));
        // An image's colorize paint, a Repeater's generated color and what a dynamic symbol's instance
        // paints its art with.
        let extras = [&m.extras().colorize, &m.extras().repeater_color].into_iter().filter_map(|p| p.as_deref());
        extras.chain(vectorcraft_doc::swatches::override_paints(m)).for_each(|p| paint_refs(p, f));
        if let Some(dimension) = &m.extras().dimension {
            f(Ref::DimensionFamily(&dimension.options.font_family));
        }
        if let Some(id) = m.extras().graphic_style {
            f(Ref::Style(id));
        }
        if let Some(mask) = &m.extras().mask {
            node_refs(&mask.art, f);
        }
        // A color-masked image's masked pixels go with it.
        if let Some(cm) = Document::color_mask_of(m) {
            f(Ref::Name(Res::Image, &cm.key));
        }
        // A graph keeps paints and style names for its series and labels, which a redraw gives them.
        if let Some(g) = m.extras().graph.as_deref() {
            vectorcraft_doc::swatches::graph_paints(m).for_each(|p| paint_refs(p, f));
            let l = &g.label_styles;
            for st in [&l.values, &l.categories, &l.legend].into_iter().flatten() {
                f(Ref::Family(&st.font_family));
                if let Some(s) = &st.style_name {
                    f(Ref::Name(Res::CharStyle, s));
                }
            }
            for s in [&l.values_para, &l.categories_para, &l.legend_para].into_iter().flatten().filter_map(|pa| pa.style_name.as_ref()) {
                f(Ref::Name(Res::ParaStyle, s));
            }
            // The designs its series draw their markers, columns or bars with.
            for d in g.series_markers.iter().flatten().chain(g.series_columns.iter().flatten().map(|c| &c.design)) {
                f(Ref::Name(Res::GraphDesign, d));
            }
        }
        match &m.kind {
            NodeKind::Text(t) => {
                for r in &t.runs {
                    f(Ref::Family(&r.style.font_family));
                    paint_refs(&r.style.fill, f);
                    paint_refs(&r.style.stroke, f);
                    if let Some(s) = &r.style.style_name {
                        f(Ref::Name(Res::CharStyle, s));
                    }
                    // An inline graphic shows a symbol's art.
                    if let Some(inline) = &r.inline {
                        f(Ref::Name(Res::Symbol, &inline.symbol));
                    }
                }
                for s in t.para_styles().filter_map(|pa| pa.style_name.as_ref()) {
                    f(Ref::Name(Res::ParaStyle, s));
                }
                // The fonts its file carried travel with it, as images do.
                for ff in t.file_fonts.iter().flat_map(|ff| &ff.fonts) {
                    f(Ref::Name(Res::Image, &ff.key));
                }
            }
            NodeKind::Image(im) => {
                f(Ref::Name(Res::Image, &im.key));
                if let Some(link) = &im.link {
                    f(Ref::ImagePlates(&im.key, link));
                }
            }
            NodeKind::PlacedDocument(pl) => {
                f(Ref::Name(Res::Image, &pl.key));
                f(Ref::Placed(m, &pl.key));
            }
            NodeKind::SymbolInstance { symbol, .. } => f(Ref::Name(Res::Symbol, symbol)),
            NodeKind::Mesh(m) => m.points.iter().for_each(|p| paint_refs(&p.paint(), f)),
            _ => {}
        }
    });
}

/// The `(name, xml)` of `e` when it is an SVG filter effect.
fn filter_of(e: &Effect) -> Option<(String, String)> {
    let text = |k: &str| e.params.get(k).and_then(Value::as_str).map(str::to_string);
    if e.id != Appearance::SVG_FILTER {
        return None;
    }
    Some((text("name")?, text("xml")?))
}

/// The SVG filter effects of appearance `a` (its own and its fills' and strokes').
fn appearance_filters(a: &Appearance, out: &mut BTreeSet<(String, String)>) {
    let items = a.items.iter().flat_map(|i| i.effects().iter());
    out.extend(a.effects.iter().chain(items).filter_map(filter_of));
}

/// The SVG filter effects in the subtree of `n` (opacity-mask art included).
fn node_filters(n: &Node, out: &mut BTreeSet<(String, String)>) {
    n.walk(&mut |m| {
        node_looks(m).for_each(|ap| appearance_filters(ap, out));
        if let Some(mask) = &m.extras().mask {
            node_filters(&mask.art, out);
        }
    });
}

/// The names the SVG filter effects of appearance `a` give (its own and its fills' and strokes').
fn appearance_filter_names(a: &Appearance, out: &mut BTreeSet<String>) {
    let items = a.items.iter().flat_map(|i| i.effects().iter());
    let named = a.effects.iter().chain(items).filter(|e| e.id == Appearance::SVG_FILTER);
    out.extend(named.filter_map(|e| e.params.get("name").and_then(Value::as_str)).map(str::to_string));
}

/// The names the SVG filter effects in the subtree of `n` give (opacity-mask art included).
fn node_filter_names(n: &Node, out: &mut BTreeSet<String>) {
    n.walk(&mut |m| {
        node_looks(m).for_each(|ap| appearance_filter_names(ap, out));
        if let Some(mask) = &m.extras().mask {
            node_filter_names(&mask.art, out);
        }
    });
}

/// A global or spot colour of its own (not a tint of another swatch): what colours link to.
fn is_base(w: &Swatch) -> bool {
    (w.global || w.spot) && matches!(w.paint, Paint::Solid { swatch: None, .. })
}

/// Are the tints of `w`, a swatch of `d`, mixed from the RGB color `source`, or from none when that is
/// `None`? Only a CMYK document mixes them from one ([`Document::own_ink`]).
fn tints_alike(d: &Document, w: &Swatch, source: Option<Color>) -> bool {
    d.color_mode != ColorMode::Cmyk || d.own_ink(w).and_then(|ink| ink.tints) == source
}

/// The definitions references lead to: a document's, or the clipboard's own.
struct Defs<'a> {
    images: &'a BTreeMap<String, vectorcraft_doc::ImageBlob>,
    swatches: Vec<&'a Swatch>,
    symbols: &'a [Symbol],
    patterns: &'a [PatternDef],
    styles: &'a [GraphicStyle],
    char_styles: &'a [TextStyleDef],
    para_styles: &'a [TextStyleDef],
    brushes: Brushes<'a>,
    graph_designs: &'a [GraphDesign],
    /// The placed files references are followed into; `None` keeps to the document's own
    /// definitions, with a placed file's brush looked up in them by its name.
    placed: Option<PlacedArt<'a>>,
    /// Where each name is defined, built the first time a kind is followed.
    index: DefIndex,
}

/// The placed files of a document that holds their resources and names the brushes of their strokes
/// ([`Document::with_placed_art`], [`vectorcraft_brush::with_placed_brushes`]).
#[derive(Clone, Copy)]
struct PlacedArt<'a> {
    doc: &'a Document,
    /// The art written for a placed document's object; `None` when none of it is.
    written: &'a dyn Fn(&Node) -> Option<Node>,
}

/// The positions of a kind's definitions by name.
type NameIndex = HashMap<String, Vec<usize>>;

/// [`Defs`]' definitions by name (graphic styles by id), each kind indexed the first time a
/// reference to it is followed: finding a name's definitions by scanning them all made a
/// document or library of N definitions that use each other cost N² comparisons.
#[derive(Default)]
struct DefIndex {
    swatches: OnceCell<NameIndex>,
    /// The swatches that are tints, by the name of the swatch each is a tint of.
    tints: OnceCell<NameIndex>,
    symbols: OnceCell<NameIndex>,
    variants: VariantLookup,
    patterns: OnceCell<NameIndex>,
    styles: OnceCell<HashMap<u32, Vec<usize>>>,
    char_styles: OnceCell<NameIndex>,
    para_styles: OnceCell<NameIndex>,
    brushes: OnceCell<NameIndex>,
    graph_designs: OnceCell<NameIndex>,
    /// The Normal styles of a document and what they use ([`Defs::normal`]).
    normal: OnceCell<(super::NormalType, Used)>,
}

/// The positions in `list` of the items of each name, which `index` holds (built from `list` the first
/// time).
fn index_of<'i, T>(index: &'i OnceCell<NameIndex>, list: &[T], name_of: impl Fn(&T) -> &str) -> &'i NameIndex {
    index.get_or_init(|| {
        let mut by: NameIndex = HashMap::new();
        for (i, item) in list.iter().enumerate() {
            #[cfg(test)]
            counts::read_name();
            by.entry(name_of(item).to_string()).or_default().push(i);
        }
        by
    })
}

/// The items of `list` named `name`, in order, with their positions in `index` ([`index_of`]).
fn named<'l, T>(index: &OnceCell<NameIndex>, list: &'l [T], name_of: impl Fn(&T) -> &str, name: &str) -> impl Iterator<Item = &'l T> {
    let at: &[usize] = index_of(index, list, name_of).get(name).map_or(&[], Vec::as_slice);
    at.iter().filter_map(move |&i| list.get(i))
}

/// Copies of the items of `list` with one of `names`, in the order of `list`, with their positions in
/// `index` ([`index_of`]). Without names `list` is not read.
fn picked<T: Clone>(index: &OnceCell<NameIndex>, list: &[T], name_of: impl Fn(&T) -> &str, names: Option<&BTreeSet<String>>) -> Vec<T> {
    let Some(names) = names.filter(|names| !names.is_empty()) else { return vec![] };
    let index = index_of(index, list, name_of);
    let mut at: Vec<usize> = names.iter().filter_map(|name| index.get(name)).flatten().copied().collect();
    at.sort_unstable();
    at.into_iter().filter_map(|i| list.get(i)).cloned().collect()
}

/// How many names of the lists of documents have been read, for the tests.
#[cfg(test)]
pub(crate) mod counts {
    use std::cell::Cell;

    thread_local! {
        static NAMES_READ: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts one name that goes into an index.
    pub(super) fn read_name() {
        NAMES_READ.with(|n| n.set(n.get() + 1));
    }

    /// The names that [`super::DefIndex`], [`super::NameList`] and [`super::SwatchIndex`] have read on
    /// this thread.
    pub(crate) fn names_read() -> usize {
        NAMES_READ.with(Cell::get)
    }
}

/// The brushes references lead to: a document's library, read the first time a brush is used,
/// or the clipboard's own.
enum Brushes<'a> {
    Lazy(&'a Document, &'a OnceCell<Vec<Brush>>, fn(&Document) -> Vec<Brush>),
    Ready(&'a [Brush]),
}

impl<'a> Brushes<'a> {
    fn get(&self) -> &'a [Brush] {
        match *self {
            Brushes::Lazy(d, cell, read) => cell.get_or_init(|| read(d)),
            Brushes::Ready(list) => list,
        }
    }
}

impl<'a> Defs<'a> {
    /// `d`'s definitions; `brushes` holds its brush library once a brush is used.
    fn of(d: &'a Document, brushes: &'a OnceCell<Vec<Brush>>) -> Self {
        Self {
            images: &d.images,
            swatches: d.swatches_iter().collect(),
            symbols: &d.symbols,
            patterns: &d.patterns,
            styles: &d.graphic_styles,
            char_styles: &d.char_styles,
            para_styles: &d.para_styles,
            brushes: Brushes::Lazy(d, brushes, vectorcraft_brush::library),
            graph_designs: &d.graph_designs,
            placed: None,
            index: DefIndex::default(),
        }
    }

    /// What the references of each definition but the images lead out of. It reads the brush library.
    fn sources(&self) -> Vec<(DefKey, Source<'a>)> {
        fn all<'s>(res: Res, name: &str, sources: impl IntoIterator<Item = Source<'s>>) -> impl Iterator<Item = (DefKey, Source<'s>)> {
            sources.into_iter().map(move |source| ((res, name.to_string()), source))
        }
        let mut out = vec![];
        for s in self.symbols {
            out.extend(all(Res::Symbol, &s.name, [Source::Node(&s.art)]));
        }
        for p in self.patterns {
            out.extend(all(Res::Pattern, &p.name, p.art.iter().map(|art| Source::Node(art))));
        }
        for w in &self.swatches {
            out.extend(all(Res::Swatch, &w.name, [Source::Paint(&w.paint)]));
        }
        for g in self.styles {
            out.extend(all(Res::GraphicStyle, &g.id.to_string(), [Source::Appearance(&g.appearance)]));
        }
        for s in self.char_styles {
            out.extend(all(Res::CharStyle, &s.name, [Source::Attrs(&s.attrs)]));
        }
        for s in self.para_styles {
            out.extend(all(Res::ParaStyle, &s.name, [Source::Attrs(&s.attrs), Source::Attrs(&s.char_attrs)]));
        }
        for b in self.brushes.get() {
            out.extend(all(Res::Brush, &b.name, b.art().into_iter().map(Source::Node)));
        }
        for g in self.graph_designs {
            out.extend(all(Res::GraphDesign, &g.name, [Source::Node(&g.art)]));
        }
        out
    }

    /// The positions of the swatches that are tints, by the name of the swatch each is a tint of.
    fn tints(&self) -> &NameIndex {
        self.index.tints.get_or_init(|| {
            let mut by: NameIndex = HashMap::new();
            for (i, w) in self.swatches.iter().enumerate() {
                if let Some((base, _)) = w.tint_of() {
                    by.entry(base.to_string()).or_default().push(i);
                }
            }
            by
        })
    }

    /// The positions of the graphic styles with each id.
    fn style_ids(&self) -> &HashMap<u32, Vec<usize>> {
        self.index.styles.get_or_init(|| {
            let mut by: HashMap<u32, Vec<usize>> = HashMap::new();
            for (i, g) in self.styles.iter().enumerate() {
                by.entry(g.id).or_default().push(i);
            }
            by
        })
    }

    /// The Normal styles of `src`, the document of these definitions, and what they use.
    fn normal(&self, src: &Document) -> &(super::NormalType, Used) {
        self.index.normal.get_or_init(|| {
            let normal = super::NormalType::of(src);
            let mut used = Used::default();
            let styles = [&normal.char_style, &normal.para_style].into_iter().flatten();
            used.follow(self, styles.flat_map(|s| [Source::Attrs(&s.attrs), Source::Attrs(&s.char_attrs)]).collect());
            (normal, used)
        })
    }
}

/// What references lead out of.
enum Source<'a> {
    Node(&'a Node),
    /// Art of a placed file or of one of its brushes.
    Placed(Arc<Node>),
    Appearance(&'a Appearance),
    Attrs(&'a Map<String, Value>),
    Paint(&'a Paint),
}

impl Source<'_> {
    /// Every reference in it.
    fn refs(&self, f: Visit) {
        match self {
            Source::Node(n) => node_refs(n, f),
            Source::Placed(n) => node_refs(n, f),
            Source::Appearance(a) => appearance_refs(a, f),
            Source::Attrs(a) => attrs_refs(a, f),
            Source::Paint(p) => paint_refs(p, f),
        }
    }
}

/// The resources a set of objects uses, through the definitions they lead to.
#[derive(Default)]
pub(super) struct Used {
    names: BTreeMap<Res, BTreeSet<String>>,
    /// Whether what plug-in effects can name counts as used ([`Ref::Setting`], [`Ref::PaintedOutput`]).
    follow_settings: bool,
    /// Whether every swatch and pattern was noted for a [`Ref::PaintedOutput`].
    all_paints: bool,
    image_plates: BTreeSet<String>,
    mapped_images: BTreeMap<String, BTreeSet<PlateMapping>>,
    /// The tints (below 100 %) of each swatch used, as [`tint_key`] gives them.
    tints: HashMap<String, HashSet<u32>>,
    styles: BTreeSet<u32>,
    /// The font families named, lowercased.
    families: BTreeSet<String>,
    /// Those of [`Self::families`] that dimensions name.
    dimension_families: BTreeSet<String>,
    /// The brushes of placed files followed: (the file's key, the brush's name).
    placed_brushes: BTreeSet<(String, String)>,
    /// The keys of the placed files whose art was followed.
    placed_files: BTreeSet<String>,
    /// The art of those brushes and files.
    placed_art: Vec<Arc<Node>>,
}

type PlateMapping = (BTreeMap<String, String>, BTreeSet<String>);

/// Tint `t` as a set holds it: equal tints, 0 and -0 included, have one key.
fn tint_key(t: f32) -> u32 {
    (t + 0.0).to_bits()
}

impl Used {
    /// The usable composite fonts whose families this art names.
    fn composite_fonts_from(&self, src: &Document) -> Vec<CompositeFont> {
        let usable = CompositeFont::usable(&src.composite_fonts);
        let fonts = usable.as_deref().unwrap_or(&src.composite_fonts);
        fonts.iter().filter(|f| self.families.contains(&f.name.to_lowercase())).cloned().collect()
    }

    fn of<'a>(defs: &Defs<'a>, nodes: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut used = Used::default();
        used.follow(defs, nodes.into_iter().map(Source::Node).collect());
        used
    }

    /// Every character style of `defs` (with `chars`) and every paragraph style (with `paras`), and
    /// the resources they use, styles of the other kind included.
    fn of_text_styles(defs: &Defs<'_>, chars: bool, paras: bool) -> Self {
        let mut used = Used::default();
        let mut todo = vec![];
        for s in defs.char_styles.iter().filter(|_| chars) {
            used.note(defs, Ref::Name(Res::CharStyle, &s.name), &mut todo);
        }
        for s in defs.para_styles.iter().filter(|_| paras) {
            used.note(defs, Ref::Name(Res::ParaStyle, &s.name), &mut todo);
        }
        used.follow(defs, todo);
        used
    }

    /// Note the references of `todo`'s sources and of the definitions they lead to.
    fn follow<'a>(&mut self, defs: &Defs<'a>, mut todo: Vec<Source<'a>>) {
        while let Some(src) = todo.pop() {
            src.refs(&mut |r| self.note(defs, r, &mut todo));
        }
    }

    /// Note `r`; a definition seen for the first time joins `todo`.
    fn note<'a>(&mut self, defs: &Defs<'a>, r: Ref<'_>, todo: &mut Vec<Source<'a>>) {
        let (res, name) = match r {
            Ref::Style(id) => {
                if self.styles.insert(id) && id != 0 {
                    let at = defs.style_ids().get(&id).map_or(&[][..], Vec::as_slice);
                    todo.extend(at.iter().filter_map(|&i| defs.styles.get(i)).map(|g| Source::Appearance(&g.appearance)));
                }
                return;
            }
            Ref::Swatch(name, tint) => {
                if tint < 1.0 && !self.has_tint(name, tint) {
                    self.tints.entry(name.to_string()).or_default().insert(tint_key(tint));
                }
                (Res::Swatch, name)
            }
            Ref::ImagePlates(key, link) => {
                self.mapped_images.entry(key.to_string()).or_default().insert((link.plate_names.clone(), link.absent_plates.clone()));
                for name in link.plate_names.values() {
                    self.image_plates.insert(name.clone());
                    self.note(defs, Ref::Name(Res::Swatch, name), todo);
                }
                return;
            }
            Ref::Family(name) => {
                self.families.insert(name.to_lowercase());
                return;
            }
            Ref::DimensionFamily(name) => {
                self.families.insert(name.to_lowercase());
                self.dimension_families.insert(name.to_lowercase());
                return;
            }
            Ref::PlacedBrush(key, name) => {
                let Some(files) = defs.placed else {
                    self.note(defs, Ref::Name(Res::Brush, name), todo);
                    return;
                };
                if !self.placed_brushes.insert((key.to_string(), name.to_string())) {
                    return;
                }
                match vectorcraft_brush::placed_brush_with_resources(files.doc, key, name) {
                    // The stroke takes the document's own brush, as the writers draw it
                    // ([`vectorcraft_brush::resolve_stroke`]).
                    Some((_, true)) if !files.doc.holds_placed_resources(key) => self.note(defs, Ref::Name(Res::Brush, name), todo),
                    Some((brush, _)) => {
                        for art in brush.art() {
                            self.follow_placed(art.clone(), todo);
                        }
                    }
                    None => {}
                }
                return;
            }
            Ref::Placed(node, key) => {
                if let Some(files) = defs.placed
                    && !self.placed_files.contains(key)
                    && let Some(art) = (files.written)(node)
                {
                    self.placed_files.insert(key.to_string());
                    self.follow_placed(art, todo);
                }
                return;
            }
            Ref::Setting(name) => {
                if self.follow_settings {
                    self.note_name(defs, Res::Swatch, name, todo);
                    self.note_name(defs, Res::Pattern, name, todo);
                }
                return;
            }
            Ref::PaintedOutput => {
                if self.follow_settings && !std::mem::replace(&mut self.all_paints, true) {
                    defs.swatches.iter().for_each(|w| self.note_name(defs, Res::Swatch, &w.name, todo));
                    defs.patterns.iter().for_each(|p| self.note_name(defs, Res::Pattern, &p.name, todo));
                }
                return;
            }
            Ref::Name(res, name) => (res, name),
        };
        self.note_name(defs, res, name, todo);
    }

    fn note_name<'a>(&mut self, defs: &Defs<'a>, res: Res, name: &str, todo: &mut Vec<Source<'a>>) {
        let set = self.names.entry(res).or_default();
        if set.contains(name) {
            return;
        }
        set.insert(name.to_string());
        let ix = &defs.index;
        match res {
            Res::Image => {
                if let Some(blob) = defs.images.get(name) {
                    for (ink, _) in blob.spot_plates() {
                        self.note_name(defs, Res::Swatch, &ink, todo);
                    }
                }
            }
            // A tint swatch's base, a gradient swatch's linked stops.
            Res::Swatch => todo.extend(named(&ix.swatches, &defs.swatches, |w| &w.name, name).map(|w| Source::Paint(&w.paint))),
            Res::Symbol => todo.extend(named(&ix.symbols, defs.symbols, |s| &s.name, name).map(|s| Source::Node(&s.art))),
            Res::Pattern => todo.extend(named(&ix.patterns, defs.patterns, |p| &p.name, name).flat_map(|p| p.art.iter().map(|a| Source::Node(a)))),
            Res::CharStyle => todo.extend(named(&ix.char_styles, defs.char_styles, |s| &s.name, name).map(|s| Source::Attrs(&s.attrs))),
            Res::ParaStyle => todo.extend(
                named(&ix.para_styles, defs.para_styles, |s| &s.name, name).flat_map(|s| [Source::Attrs(&s.attrs), Source::Attrs(&s.char_attrs)]),
            ),
            // A scatter or art brush's art, a pattern brush's tiles.
            Res::Brush => todo.extend(named(&ix.brushes, defs.brushes.get(), |b| &b.name, name).flat_map(|b| b.art().into_iter().map(Source::Node))),
            Res::GraphDesign => todo.extend(named(&ix.graph_designs, defs.graph_designs, |g| &g.name, name).map(|g| Source::Node(&g.art))),
            _ => {}
        }
    }

    /// Keep `art`, a placed file's or that of one of its brushes, and follow it too.
    fn follow_placed(&mut self, art: Node, todo: &mut Vec<Source<'_>>) {
        let art = Arc::new(art);
        self.placed_art.push(art.clone());
        todo.push(Source::Placed(art));
    }

    fn has(&self, r: Res, name: &str) -> bool {
        self.names.get(&r).is_some_and(|s| s.contains(name))
    }
    fn has_tint(&self, name: &str, tint: f32) -> bool {
        self.tints.get(name).is_some_and(|tints| tints.contains(&tint_key(tint)))
    }
    /// Does the clipboard carry swatch `w`: a used global or spot colour or gradient swatch, or a
    /// tint swatch of a tint used? (Never the built-in Registration swatch.)
    fn carries(&self, w: &Swatch) -> bool {
        let named = is_base(w) || matches!(w.paint, Paint::Gradient(_));
        !w.is_reserved() && (named && self.has(Res::Swatch, &w.name) || w.tint_of().is_some_and(|(b, t)| self.has_tint(b, t)))
    }

    /// The swatches of `defs` that the clipboard carries ([`Self::carries`]), in their order.
    fn swatches<'a>(&self, defs: &Defs<'a>) -> Vec<&'a Swatch> {
        let Some(names) = self.names.get(&Res::Swatch) else { return vec![] };
        let (by_name, tints) = (index_of(&defs.index.swatches, &defs.swatches, |w| &w.name), defs.tints());
        let named = names.iter().filter_map(|name| by_name.get(name));
        let tinted = self.tints.keys().filter_map(|base| tints.get(base));
        let at: BTreeSet<usize> = named.chain(tinted).flatten().copied().collect();
        at.into_iter().filter_map(|i| defs.swatches.get(i).copied()).filter(|w| self.carries(w)).collect()
    }

    /// Copies of the graphic styles of `defs` it uses, in their order.
    fn graphic_styles(&self, defs: &Defs<'_>) -> Vec<GraphicStyle> {
        let ids = self.styles.iter().filter(|id| **id != 0);
        let mut at: Vec<usize> = ids.filter_map(|id| defs.style_ids().get(id)).flatten().copied().collect();
        at.sort_unstable();
        at.into_iter().filter_map(|i| defs.styles.get(i)).cloned().collect()
    }
}

/// Keep the symbols and patterns that `doc`'s layers use directly or through the definitions they
/// reach.
pub(in crate::cmd) fn retain_art_symbols_and_patterns(doc: &mut Document) {
    if doc.symbols.is_empty() && doc.patterns.is_empty() {
        return;
    }
    let used = {
        let brushes = OnceCell::new();
        let defs = Defs::of(doc, &brushes);
        let layers = doc.layers.iter().map(|n| &**n);
        Used::of(&defs, layers)
    };
    doc.symbols.retain(|s| used.has(Res::Symbol, &s.name));
    doc.patterns.retain(|p| used.has(Res::Pattern, &p.name));
}

/// Finds the objects whose art uses one of some symbols and patterns of a document, directly or through
/// the definitions it reaches.
pub(in crate::cmd) struct ArtUsers {
    /// Those symbols and patterns, and the definitions that use one of them.
    leading: BTreeSet<DefKey>,
}

/// A definition by its kind and name, a graphic style by its id.
type DefKey = (Res, String);

/// The definition that `r` leads to, except images and fonts, which use no others.
fn definition_of(r: &Ref<'_>) -> Option<DefKey> {
    Some(match r {
        Ref::Name(Res::Image, _) => return None,
        Ref::Name(res, name) => (*res, name.to_string()),
        Ref::Swatch(name, _) => (Res::Swatch, name.to_string()),
        Ref::PlacedBrush(_, name) => (Res::Brush, name.to_string()),
        Ref::Style(id) => (Res::GraphicStyle, id.to_string()),
        _ => return None,
    })
}

impl ArtUsers {
    /// For the symbols and patterns of `doc` with art that `holds` is true for. It reads each definition
    /// once, whichever of them use each other, and none when `holds` is true for no art.
    pub(in crate::cmd) fn of(doc: &Document, holds: impl Fn(&Node) -> bool) -> Self {
        let symbols = doc.symbols.iter().filter(|s| holds(&s.art)).map(|s| (Res::Symbol, s.name.clone()));
        let patterns = doc.patterns.iter().filter(|p| p.art.iter().any(|art| holds(art))).map(|p| (Res::Pattern, p.name.clone()));
        let mut todo: Vec<DefKey> = symbols.chain(patterns).collect();
        let mut leading = BTreeSet::new();
        if todo.is_empty() {
            return Self { leading };
        }
        let brushes = OnceCell::new();
        let mut users: BTreeMap<DefKey, Vec<DefKey>> = BTreeMap::new();
        for (key, source) in Defs::of(doc, &brushes).sources() {
            let mut uses = BTreeSet::new();
            source.refs(&mut |r| uses.extend(definition_of(&r)));
            for used in uses {
                users.entry(used).or_default().push(key.clone());
            }
        }
        while let Some(key) = todo.pop() {
            todo.extend(users.remove(&key).into_iter().flatten());
            leading.insert(key);
        }
        Self { leading }
    }

    /// Whether the art of `n` uses one of the symbols and patterns.
    pub(in crate::cmd) fn includes(&self, n: &Node) -> bool {
        if self.leading.is_empty() {
            return false;
        }
        let mut uses = false;
        node_refs(n, &mut |r| uses = uses || definition_of(&r).is_some_and(|key| self.leading.contains(&key)));
        uses
    }
}

/// The keys of the images and placed documents that `art` shows in `doc`, those in the definitions it
/// leads to included ([`Used`]). A definition that nothing in `art` uses, such as a brush no stroke
/// has, does not count. What plug-in effects can name counts as used.
pub(in crate::cmd) fn used_images(doc: &Document, art: &Node) -> BTreeSet<String> {
    let library = OnceCell::new();
    let defs = Defs::of(doc, &library);
    let mut used = Used { follow_settings: true, ..Used::default() };
    used.follow(&defs, vec![Source::Node(art)]);
    used.names.remove(&Res::Image).unwrap_or_default()
}

/// What a preview of some art shows besides the art itself ([`art_resources`]).
pub struct ArtResources {
    /// Changes when any resource the art uses changes, and only then.
    pub key: u64,
    /// The art and image bytes counted in `key` by their address, held weakly: their allocations
    /// stay theirs (no other art can take an address) for as long as the key is kept.
    _kept: (Vec<std::sync::Weak<Node>>, Vec<std::sync::Weak<Vec<u8>>>),
}

/// The resources `art` uses in `doc`, through the definitions they lead to as Copy follows them
/// ([`Used`]): images, symbols (their 9-slice guides and natural size too), patterns (tile type,
/// overlap and spacing too), swatches (linked colours, tints, gradient swatches; colour groups'
/// included), character and paragraph styles,
/// brushes, graph designs and graphic styles, and the document's Spot Colors and Don't Fill Open
/// Paths options. Art and image bytes count
/// by identity, the other definitions by their saved form: working the key out walks `art` and
/// the definitions it leads to, and reads separated image directories for their spot swatch dependencies.
pub fn art_resources<'a>(doc: &'a Document, art: impl IntoIterator<Item = &'a Node>) -> ArtResources {
    use std::hash::{Hash, Hasher};
    let library = OnceCell::new();
    let defs = Defs::of(doc, &library);
    // The art's references shortened to the brush library's life.
    let mut nodes: Vec<&Node> = vec![];
    for n in art {
        nodes.push(n);
    }
    let used = Used::of(&defs, nodes);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut kept = (vec![], vec![]);
    fn saved(h: &mut impl Hasher, v: &impl serde::Serialize) {
        serde_json::to_vec(v).unwrap_or_default().hash(h);
    }
    fn node(h: &mut impl Hasher, kept: &mut Vec<std::sync::Weak<Node>>, a: &Arc<Node>) {
        (Arc::as_ptr(a) as usize).hash(h);
        kept.push(Arc::downgrade(a));
    }
    let ix = &defs.index;
    for (res, names) in &used.names {
        for name in names {
            (*res as u8, name).hash(&mut h);
            match res {
                Res::Image => {
                    if let Some(b) = doc.images.get(name) {
                        b.mime.hash(&mut h);
                        for bytes in std::iter::once(&b.bytes).chain(&b.proxy) {
                            (Arc::as_ptr(bytes) as usize).hash(&mut h);
                            kept.1.push(Arc::downgrade(bytes));
                        }
                    }
                }
                Res::Symbol => {
                    named(&ix.symbols, defs.symbols, |s| &s.name, name).for_each(|s| node(&mut h, &mut kept.0, &s.art));
                    // The document keeps these beside the symbol, so its art stays as it is when they change.
                    doc.symbol_nine_slice(name).map(|g| [g.left, g.top, g.right, g.bottom].map(f64::to_bits)).hash(&mut h);
                    doc.symbol_natural_xf(name).as_coeffs().map(f64::to_bits).hash(&mut h);
                }
                Res::Pattern => {
                    for p in named(&ix.patterns, defs.patterns, |p| &p.name, name) {
                        saved(&mut h, &PatternDef { art: vec![], ..p.clone() });
                        p.art.iter().for_each(|a| node(&mut h, &mut kept.0, a));
                    }
                }
                Res::CharStyle => named(&ix.char_styles, defs.char_styles, |s| &s.name, name).for_each(|s| saved(&mut h, s)),
                Res::ParaStyle => named(&ix.para_styles, defs.para_styles, |s| &s.name, name).for_each(|s| saved(&mut h, s)),
                Res::Brush => named(&ix.brushes, defs.brushes.get(), |b| &b.name, name).for_each(|b| saved(&mut h, b)),
                Res::GraphDesign => named(&ix.graph_designs, defs.graph_designs, |g| &g.name, name).for_each(|g| node(&mut h, &mut kept.0, &g.art)),
                // Swatches below (tints count too); graphic styles go by id.
                Res::Swatch | Res::GraphicStyle => {}
            }
        }
    }
    for w in doc.swatches_iter().filter(|w| used.carries(w) || used.has(Res::Swatch, &w.name)) {
        saved(&mut h, w);
    }
    for g in doc.graphic_styles.iter().filter(|g| g.id != 0 && used.styles.contains(&g.id)) {
        saved(&mut h, g);
    }
    if used.names.contains_key(&Res::Swatch) {
        doc.spot_use_lab.hash(&mut h);
        for (name, source) in doc.tint_sources.iter().filter(|(name, _)| used.has(Res::Swatch, name)) {
            name.hash(&mut h);
            saved(&mut h, source);
        }
    }
    // Decides whether the art's open paths show their fills.
    doc.setup.dont_fill_open_paths.hash(&mut h);
    ArtResources { key: h.finish(), _kept: kept }
}

/// A resource list entry known by its name.
trait Named: Clone {
    fn name(&self) -> &str;
    fn set_name(&mut self, name: String);
}

macro_rules! named {
    ($($t:ty),+) => {$(
        impl Named for $t {
            fn name(&self) -> &str {
                &self.name
            }
            fn set_name(&mut self, name: String) {
                self.name = name;
            }
        }
    )+};
}
named!(Symbol, TextStyleDef, Brush);

/// Where a pasted resource ended up in the document.
enum Placed {
    /// The document's own of that name is used.
    Existing,
    /// The document's own numbered copy ("Name 2", from an earlier paste) is used.
    Reused(String),
    Added,
    /// Added under a free name.
    Renamed(String),
}

impl Placed {
    /// The document's own `name` is used for `from`.
    fn found(from: &str, name: &str) -> Self {
        if name == from { Placed::Existing } else { Placed::Reused(name.to_string()) }
    }
    /// Added as `name`, which `from` was free or not.
    fn added(from: &str, name: String) -> Self {
        if name == from { Placed::Added } else { Placed::Renamed(name) }
    }
    /// The name of the definition the paste added (`None` when the document's own is used).
    fn new_name(&self, from: &str) -> Option<String> {
        match self {
            Placed::Existing | Placed::Reused(_) => None,
            Placed::Added => Some(from.to_string()),
            Placed::Renamed(n) => Some(n.clone()),
        }
    }
}

/// Is `name` `base` or a numbered copy of it ("base 2")?
fn copy_of(base: &str, name: &str) -> bool {
    name == base || name.strip_prefix(base).and_then(|r| r.strip_prefix(' ')).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The `i`th numbered copy of a Kinsoku Shori set's name `base` ("name 2"), within
/// [`KINSOKU_NAME_MAX`]: when it would be too long, the number takes the place of the name's last
/// characters, and spaces left at the end of what remains are dropped.
fn numbered_kinsoku_name(base: &str, i: usize) -> String {
    let number = format!(" {i}");
    let head: String = base.chars().take(KINSOKU_NAME_MAX.saturating_sub(number.chars().count())).collect();
    format!("{}{number}", head.trim_end())
}

/// [`unique_name`] for a pasted Kinsoku Shori set among `sets` (a document's custom sets, any
/// case), with names that fit [`KINSOKU_NAME_MAX`] ([`numbered_kinsoku_name`]).
fn unique_kinsoku_name(base: &str, sets: &[KinsokuSet]) -> String {
    let taken = |n: &str| KinsokuSet::named(sets, n).is_some();
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|i| numbered_kinsoku_name(base, i)).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

/// Is `name` (any case) the Kinsoku Shori set name `base` or a numbered copy of it, as
/// [`unique_kinsoku_name`] names one?
fn kinsoku_copy_of(base: &str, name: &str) -> bool {
    KinsokuSet::same_name(base, name)
        || name.rsplit_once(' ').is_some_and(|(_, n)| {
            !n.is_empty()
                && n.bytes().all(|b| b.is_ascii_digit())
                && n.parse::<usize>().is_ok_and(|i| i >= 2 && KinsokuSet::same_name(&numbered_kinsoku_name(base, i), name))
        })
}

/// The document's own resource for pasted resource `name`, among the document's `names`: the
/// one of that name when `same` holds for it (or, pasting back into the source document, at all),
/// else a numbered copy of it (added by an earlier paste) that is the same. `None`: add it.
fn existing<'a>(name: &str, names: impl IntoIterator<Item = &'a str>, same_doc: bool, same: impl Fn(&str) -> bool) -> Option<Placed> {
    existing_matching(name, names, same_doc, same, |n| copy_of(name, n))
}

/// The keys of `images` that are `key` or start with it and a space, as its numbered copies do,
/// found without going through the other keys.
fn image_copies<'a>(images: &'a BTreeMap<String, ImageBlob>, key: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    let start = format!("{key} ");
    let copies = images.range::<str, _>((Bound::Included(start.as_str()), Bound::Unbounded)).map(|(k, _)| k.as_str());
    images.get_key_value(key).map(|(k, _)| k.as_str()).into_iter().chain(copies.take_while(move |k| k.starts_with(&start)))
}

/// Resource lookup with the caller's rule for numbered copies.
fn existing_matching<'a>(
    name: &str,
    names: impl IntoIterator<Item = &'a str>,
    same_doc: bool,
    same: impl Fn(&str) -> bool,
    copy: impl Fn(&str) -> bool,
) -> Option<Placed> {
    let mut found: Vec<&str> = names.into_iter().filter(|n| copy(n)).collect();
    // The name itself first.
    found.sort_by_key(|n| *n != name);
    if same_doc && found.first() == Some(&name) {
        return Some(Placed::Existing);
    }
    found.into_iter().find(|n| same(n)).map(|n| Placed::found(name, n))
}

/// Find `item` in `list`, whose names are `names` ([`NameList::find`], `same` comparing it under the
/// entry's name), or add it under a free name.
fn place<T: Named>(list: &mut Vec<T>, names: &mut NameList, item: &T, same_doc: bool, same: impl Fn(&T, &T) -> bool) -> Placed {
    let named = |name: &str| {
        let mut c = item.clone();
        c.set_name(name.to_string());
        c
    };
    let found = names.find(item.name(), same_doc, |i| list.get(i).is_some_and(|x| same(x, &named(x.name()))));
    if let Some(x) = found.and_then(|i| list.get(i)) {
        return Placed::found(item.name(), x.name());
    }
    let name = names.free_name(item.name(), |_| false);
    names.push(&name);
    list.push(named(&name));
    Placed::added(item.name(), name)
}

/// The names of a list of a document's resources, kept as a paste adds to the list, so that each
/// pasted resource is looked up rather than searched for among all of them.
#[derive(Debug, Default)]
struct NameList {
    /// How many entries the list has.
    len: usize,
    /// Where each name is in the list, in order.
    at: HashMap<String, Vec<usize>>,
    /// The first entry of each name that is a numbered copy ("Glow 2") of a name, by the name it is
    /// numbered after, in order.
    copies: HashMap<String, Vec<usize>>,
    /// For each name numbered so far, the number its next copy is looked for from: names are only
    /// added, so the numbers below it stay taken.
    next: HashMap<String, usize>,
    /// Names that a new entry doesn't take although no entry of the list has them.
    reserved: HashSet<String>,
    /// How many names have been read or looked up.
    #[cfg(test)]
    reads: Cell<usize>,
}

impl NameList {
    fn of<'n>(names: impl IntoIterator<Item = &'n str>) -> Self {
        let mut list = Self::default();
        for name in names {
            list.push(name);
        }
        list
    }

    /// Counts one name read or looked up, for the tests.
    fn count(&self) {
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
    }

    /// Note the entry added after the others, named `name`.
    fn push(&mut self, name: &str) {
        self.count();
        #[cfg(test)]
        counts::read_name();
        let i = self.len;
        self.len += 1;
        // A copy is found by the first entry of its name only.
        if let Some(at) = self.at.get_mut(name) {
            at.push(i);
            return;
        }
        self.at.insert(name.to_string(), vec![i]);
        if numbered_name(name)
            && let Some((base, _)) = name.rsplit_once(' ')
        {
            self.copies.entry(base.to_string()).or_default().push(i);
        }
    }

    /// The entries named `name`, in order.
    fn all(&self, name: &str) -> &[usize] {
        self.count();
        self.at.get(name).map_or(&[], Vec::as_slice)
    }

    /// The first entry named `name`.
    fn first(&self, name: &str) -> Option<usize> {
        self.all(name).first().copied()
    }

    /// The first entry named `name`, then that of each numbered copy of it, as [`existing`] tries them.
    fn candidates(&self, name: &str) -> impl Iterator<Item = usize> {
        self.first(name).into_iter().chain(self.copies.get(name).into_iter().flatten().copied())
    }

    /// The document's own entry for pasted resource `name`, as [`existing`] finds it: `same` compares
    /// the entry at a position.
    fn find(&self, name: &str, same_doc: bool, same: impl Fn(usize) -> bool) -> Option<usize> {
        let own = self.first(name).filter(|_| same_doc);
        own.or_else(|| self.candidates(name).find(|&i| same(i)))
    }

    /// The name [`unique_name`] gives a new entry, which is not [`Self::reserved`] and which `taken`
    /// doesn't take either. What `taken` takes once it takes from then on.
    fn free_name(&mut self, base: &str, taken: impl Fn(&str) -> bool) -> String {
        let used = |n: &str| self.first(n).is_some() || self.reserved.contains(n) || taken(n);
        if !used(base) {
            return base.to_string();
        }
        let from = self.next.get(base).copied().unwrap_or(2);
        let free = (from..).map(|i| (i, format!("{base} {i}"))).find(|(_, n)| !used(n));
        let Some((i, name)) = free else { return base.to_string() };
        self.next.insert(base.to_string(), i.saturating_add(1));
        name
    }
}

/// The names of the text styles, symbols, patterns and brushes of the document a paste goes into,
/// each kind read the first time one of it is placed and kept as the paste adds to it.
#[derive(Debug, Default)]
struct HeldNames {
    char_styles: Option<NameList>,
    para_styles: Option<NameList>,
    symbols: Option<NameList>,
    patterns: Option<NameList>,
    brushes: Option<NameList>,
    /// The document's brush library. Each brush added goes into the stored one too.
    library: Option<Vec<Brush>>,
}

impl HeldNames {
    /// The names of the text styles, symbols, patterns or brushes (`res`) of `d`.
    fn list(&mut self, d: &Document, res: Res) -> &mut NameList {
        let styles = |list: &[TextStyleDef]| NameList::of(list.iter().map(|s| s.name.as_str()));
        match res {
            Res::CharStyle => self.char_styles.get_or_insert_with(|| styles(&d.char_styles)),
            Res::ParaStyle => self.para_styles.get_or_insert_with(|| styles(&d.para_styles)),
            Res::Symbol => self.symbols.get_or_insert_with(|| NameList::of(d.symbols.iter().map(|s| s.name.as_str()))),
            Res::Brush => self.brush_library(d).1,
            _ => self.patterns.get_or_insert_with(|| NameList::of(d.patterns.iter().map(|p| p.name.as_str()))),
        }
    }

    /// The brush library of `d` with its names. Those of stored entries that can't be read as brushes are
    /// reserved ([`vectorcraft_brush::stored_names`]).
    fn brush_library(&mut self, d: &Document) -> (&mut Vec<Brush>, &mut NameList) {
        let library = self.library.get_or_insert_with(|| vectorcraft_brush::library(d));
        let names = self.brushes.get_or_insert_with(|| NameList {
            reserved: vectorcraft_brush::stored_names(d).map(str::to_string).collect(),
            ..NameList::of(library.iter().map(|b| b.name.as_str()))
        });
        (library, names)
    }

    /// Hold the last `count` brushes of `d`, which an import has added and then relinked under their names, as the
    /// document stores them. The next import reads the library again when storing them can have changed the other
    /// brushes too ([`vectorcraft_brush::last_stored`]).
    fn relinked_brushes(&mut self, d: &Document, count: usize) {
        if let Some(library) = &mut self.library
            && let Some(others) = library.len().checked_sub(count)
            && let Some(stored) = vectorcraft_brush::last_stored(d, count)
        {
            library.truncate(others);
            library.extend(stored);
        } else {
            (self.brushes, self.library) = (None, None);
        }
    }
}

/// This cache holds the destination document's resource lookups for successive imports. Each import notes what it
/// adds. The next import that needs the brush library reads it again if any brush added by the previous import holds
/// images or placed documents or cannot be read back. A command that changes a cached list between imports notes
/// the change here or starts a new cache.
#[derive(Debug, Default)]
pub(crate) struct ImportCache {
    held: HeldNames,
    styles: Option<StyleIndex>,
    /// The swatches, once an import or [`Self::swatch`] has needed them.
    pub(in crate::cmd) swatches: Option<SwatchIndex>,
    variants: VariantLookup,
}

impl ImportCache {
    /// Note that the art that `imported` added has been laid out ([`Imported::lay_out_added`]). Where that drew the
    /// graphs in a symbol again, the changes of its instances followed in the stored brushes and the variants, so the
    /// next import reads both again.
    pub(in crate::cmd) fn laid_out(&mut self, imported: &Imported) {
        if !imported.redrawn_symbols.is_empty() {
            (self.held.brushes, self.held.library) = (None, None);
            self.variants = VariantLookup::default();
        }
    }

    /// Swatch `name` of `d` as [`Document::swatch`] finds it.
    pub(in crate::cmd) fn swatch<'d>(&mut self, d: &'d Document, name: &str) -> Option<&'d Swatch> {
        self.swatches.get_or_insert_with(|| SwatchIndex::of(d)).get(d, name)
    }

    /// The patterns of `d` that an import compares a pattern named `name` with: the first of that name, then the first
    /// of each numbered copy of it ("Dots 2"), in their order.
    pub(in crate::cmd) fn patterns_like<'d>(&mut self, d: &'d Document, name: &str) -> Vec<&'d PatternDef> {
        self.held.list(d, Res::Pattern).candidates(name).filter_map(|i| d.patterns.get(i)).collect()
    }

    /// The place of pattern `name` in the patterns of `d`, the first one of several with that name.
    pub(in crate::cmd) fn pattern_place(&mut self, d: &Document, name: &str) -> Option<usize> {
        self.held.list(d, Res::Pattern).first(name)
    }

    /// The name for a pattern added to `d` with its swatch: `base`, or the first of "`base` 2", "`base` 3" and so on
    /// that no pattern, swatch or color group of `d` has.
    pub(in crate::cmd) fn free_pattern_name(&mut self, d: &Document, base: &str) -> String {
        let swatches = self.swatches.get_or_insert_with(|| SwatchIndex::of(d));
        self.held.list(d, Res::Pattern).free_name(base, |n| swatches.taken(n))
    }

    /// Add pattern `def`, whose name is free ([`Self::free_pattern_name`]), to `d` with its swatch.
    pub(in crate::cmd) fn add_pattern(&mut self, d: &mut Document, def: PatternDef) {
        self.held.list(d, Res::Pattern).push(&def.name);
        self.swatches.get_or_insert_with(|| SwatchIndex::of(d)).note(&def.name, (0, d.swatches.len()));
        add_pattern(d, def);
    }

    /// Add graphic style `g` to `d` under a free name and id → that name.
    pub(in crate::cmd) fn add_graphic_style(&mut self, d: &mut Document, mut g: GraphicStyle) -> String {
        let index = self.styles.get_or_insert_with(|| StyleIndex::of(&d.graphic_styles));
        g.name = index.names.free_name(&g.name, |_| false);
        g.id = index.next_id(d);
        index.push(&g.name, g.id);
        let name = g.name.clone();
        d.graphic_styles.push(g);
        name
    }
}

/// Merge or Add, for a swatch whose name the document gives another colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SwatchChoice {
    #[default]
    Merge,
    Add,
}

/// The `swatchConflict` parameter: one choice for every conflict, or one per swatch name (the
/// others merge).
#[derive(Clone, Debug, Default)]
pub(crate) struct SwatchChoices {
    all: SwatchChoice,
    by_name: BTreeMap<String, SwatchChoice>,
    /// Names a swatch or pattern that comes in under a numbered name skips, each with the swatch
    /// it is reserved for, which still comes in under it when the document does not use it.
    reserved: Arc<BTreeMap<String, Swatch>>,
}

impl SwatchChoices {
    pub(crate) fn parse(cmd: &str, p: &Value) -> Result<Self> {
        let one = |v: &Value| match v.as_str() {
            Some("merge") => Ok(SwatchChoice::Merge),
            Some("add") => Ok(SwatchChoice::Add),
            _ => Err(bad(cmd, format!("swatchConflict must be \"merge\" or \"add\", not {v}"))),
        };
        match p.get("swatchConflict") {
            None | Some(Value::Null) => Ok(Self::default()),
            Some(Value::Object(m)) => Ok(Self {
                all: SwatchChoice::Merge,
                by_name: m.iter().map(|(k, v)| Ok((k.clone(), one(v)?))).collect::<Result<_>>()?,
                reserved: Arc::default(),
            }),
            Some(v) => Ok(Self { all: one(v)?, ..Self::default() }),
        }
    }
    /// Add for every conflict: each pasted swatch whose name the document gives another color
    /// comes in renamed.
    pub(crate) fn add_all() -> Self {
        Self { all: SwatchChoice::Add, ..Self::default() }
    }
    /// These choices, with numbered names skipping the names of `names` ([`SwatchChoices::reserved`]).
    pub(crate) fn reserving(self, names: &Arc<BTreeMap<String, Swatch>>) -> Self {
        Self { reserved: Arc::clone(names), ..self }
    }
    fn of(&self, name: &str) -> SwatchChoice {
        self.by_name.get(name).copied().unwrap_or(self.all)
    }
}

/// How pasted art is relinked to the document's resources. It grows with each resource the paste
/// places, so it has no `Clone`.
#[derive(Debug, Default)]
struct Relink {
    renames: BTreeMap<Res, BTreeMap<String, String>>,
    plate_names: BTreeMap<String, BTreeMap<String, String>>,
    /// An SVG filter effect's `(name, xml)` on the clipboard → its `(name, xml)` in the document
    /// ([`Clipboard::filter_links`]).
    filters: BTreeMap<(String, String), (String, String)>,
    /// Graphic style id on the clipboard → its id in the document. Links to other ids are dropped.
    styles: BTreeMap<u32, u32>,
    /// Swatch (its name in the document) → the colour linked colours show at 100 %, and how the
    /// gradient stops follow that print its ink with process plates.
    colors: BTreeMap<String, (InkColor, MixedStops)>,
    /// A custom Kinsoku set the pasted paragraphs and paragraph styles hold → the document's set
    /// they take, or none (Hard) when the document has no room for it ([`Clipboard::import_kinsoku_sets`]).
    kinsoku: HashMap<KinsokuSet, Option<Arc<KinsokuSet>>>,
    /// The families the pasted art names → the composite fonts of the document they are, or free
    /// names ([`Clipboard::import_composite_fonts`]).
    fonts: CompositeImport,
    /// The families (lowercased) that the document defines as composite fonts otherwise than the
    /// clipboard does: type set in one is measured again ([`Clipboard::redefined_families`]).
    redefined: BTreeSet<String>,
    /// A variant of a dynamic symbol on the clipboard → its base symbol's name, which an unnamed
    /// Template Repeater source that draws the variant takes ([`name_template_sources_with`]). Once the
    /// symbols are placed, only the variants that are none of that symbol in the document.
    template_names: BTreeMap<String, String>,
    /// Leave graphic style links as they are ([`Clipboard::show_merged_colors`]).
    keep_styles: bool,
    /// The document's color mode, which a pie's legend labels take their black or white in ([`Self::node`]).
    color_mode: ColorMode,
}

impl Relink {
    fn image_plate_names(&self, key: &str, names: &mut BTreeMap<String, String>, absent: &BTreeSet<String>) {
        let mut existing = BTreeSet::new();
        for (from, name) in names.iter_mut() {
            if !absent.contains(from) {
                existing.insert(name.clone());
            }
            self.name(Res::Swatch, name);
        }
        for (from, to) in self.plate_names.get(key).into_iter().flatten() {
            if !existing.contains(from) {
                names.insert(from.clone(), to.clone());
            }
        }
        names.retain(|from, to| from != to);
    }

    fn name(&self, r: Res, s: &mut String) {
        if let Some(n) = self.renames.get(&r).and_then(|m| m.get(s.as_str())) {
            *s = n.clone();
        }
    }
    /// `name` as the document knows it.
    fn renamed(&self, r: Res, name: &str) -> String {
        let mut n = name.to_string();
        self.name(r, &mut n);
        n
    }
    fn paint(&self, p: &mut Paint) {
        match p {
            Paint::Pattern { pattern, .. } => self.name(Res::Pattern, pattern),
            Paint::Gradient(g) => {
                if let Some(s) = &mut g.swatch {
                    self.name(Res::Swatch, s);
                }
            }
            _ => {}
        }
        let mut relink = |c: &mut Color, link: &mut Option<String>, tint: &mut f32| {
            if let Some(l) = link {
                self.name(Res::Swatch, l);
                if let Some((base, _)) = self.colors.get(l.as_str()) {
                    *c = base.tinted(*tint);
                }
            }
            false
        };
        p.map_links_mixing(&mut relink, &|stop| self.colors.get(stop.swatch.as_deref()?)?.1.color(stop));
        // A stop mixes its tints as the document's swatch does.
        if let Paint::Gradient(g) = p {
            for stop in &mut g.gradient.stops {
                if let Some((base, _)) = stop.swatch.as_ref().and_then(|l| self.colors.get(l)) {
                    stop.tints = base.stop_source(stop);
                }
            }
        }
    }
    fn appearance(&self, a: &mut Appearance) {
        a.map_material_texture_keys(|key| self.name(Res::Image, key));
        if !self.filters.is_empty() {
            let items = a.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
            for e in a.effects.iter_mut().chain(items) {
                if let Some((name, xml)) = filter_of(e).and_then(|k| self.filters.get(&k)) {
                    e.params["name"] = json!(name);
                    e.params["xml"] = json!(xml);
                }
            }
        }
        // A 3D effect's mapped graphics and Map Art maps follow their symbols' names in the
        // document, and the tones of a Duotone those of their swatches. Each name is looked up once,
        // so renames that chain (A to B, B to C) do not apply twice.
        let items = a.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
        for e in a.effects.iter_mut().chain(items) {
            let (key, res, field) = if vectorcraft_render::effects::takes_graphics(&e.id) {
                (vectorcraft_render::effects::GRAPHICS, Res::Symbol, "symbol")
            } else if vectorcraft_render::effects::takes_map_art(&e.id) {
                (vectorcraft_render::effects::MAP_ART, Res::Symbol, "symbol")
            } else if e.id == DUOTONE {
                ("tones", Res::Swatch, "swatch")
            } else {
                continue;
            };
            let list = e.params.get_mut(key).and_then(Value::as_array_mut);
            for g in list.into_iter().flatten() {
                if let Some(Value::String(s)) = g.get_mut(field) {
                    self.name(res, s);
                }
            }
        }
        for it in &mut a.items {
            self.paint(it.paint_mut());
            if let AppearanceItem::Stroke(l) = it
                && let Some(b) = &mut l.brush
            {
                self.name(Res::Brush, b);
            }
        }
    }
    /// Relink what a character or paragraph style sets.
    fn style(&self, s: &mut TextStyleDef) {
        self.attrs(&mut s.attrs);
        self.attrs(&mut s.char_attrs);
    }
    fn attrs(&self, a: &mut Map<String, Value>) {
        if let Some(Value::String(family)) = a.get_mut(STYLE_FAMILY) {
            self.fonts.rename(family);
        }
        if let Some(to) =
            a.get("kinsoku_set").and_then(|v| serde_json::from_value::<KinsokuSet>(v.clone()).ok()).and_then(|set| self.kinsoku.get(&set))
        {
            match to {
                Some(set) => a.insert("kinsoku_set".into(), json!(set)),
                None => {
                    a.insert("kinsoku".into(), json!(Kinsoku::Hard));
                    a.insert("kinsoku_set".into(), Value::Null)
                }
            };
        }
        for k in STYLE_PAINTS {
            let Some(before) = style_paint(a, k) else { continue };
            let mut p = before.clone();
            self.paint(&mut p);
            if p != before
                && let Ok(v) = serde_json::to_value(&p)
            {
                a.insert(k.to_string(), v);
            }
        }
    }
    /// Relink a node tree (the mirror of [`node_refs`]). A pie's legend labels in wedges that now show a color of the
    /// other darkness take the contrast a redraw sets there. `masks` is for all the trees of one pass, whose objects go on
    /// sharing their opacity masks.
    fn node(&self, n: &mut Node, masks: &mut RelinkedMasks) {
        if !self.template_names.is_empty() {
            name_template_sources_with(n, &|name| self.template_names.get(name).map(String::as_str), &mut masks.named);
        }
        let shades = crate::cmd::graph::wedge_shades(n);
        self.links(n, &mut masks.linked);
        crate::cmd::graph::follow_wedge_shades(n, &shades, self.color_mode, &mut masks.shaded);
    }
    /// [`Self::links`] for the opacity mask of `n`, once for all the objects that share its art.
    fn mask_links(&self, n: &mut Node, masks: &mut ChangedMasks) {
        let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) else { return };
        let art = masks.changed(&mask.art, |art, masks| {
            let mut art = (**art).clone();
            self.links(&mut art, masks);
            Some(Arc::new(art))
        });
        if let Some(art) = art {
            mask.art = art;
        }
    }
    /// [`Self::node`] without the legend labels' contrast.
    fn links(&self, n: &mut Node, masks: &mut ChangedMasks) {
        self.appearance(&mut n.appearance);
        let mut reset = false;
        if !self.fonts.is_empty() {
            node_families(n, &mut |family| reset |= self.fonts.rename(family));
        }
        if !self.keep_styles {
            n.extras_mut().graphic_style = n.extras().graphic_style.and_then(|id| self.styles.get(&id).copied());
        }
        self.mask_links(n, masks);
        if let Some(e) = n.extras_if_any() {
            [&mut e.colorize, &mut e.repeater_color].into_iter().filter_map(|p| p.as_deref_mut()).for_each(|p| self.paint(p));
            e.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten().for_each(|p| self.paint(p));
            e.shaper.iter_mut().flat_map(|spec| spec.looks_mut()).for_each(|look| self.appearance(look));
        }
        if let Some(cm) = n.extras_if_any().and_then(|e| e.color_mask.as_deref_mut()) {
            self.name(Res::Image, &mut cm.key);
            self.name(Res::Image, &mut cm.from);
        }
        if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
            for s in &mut g.series_paints {
                [&mut s.fill, &mut s.stroke, &mut s.band_fill].into_iter().flatten().for_each(|p| self.paint(p));
            }
            let l = &mut g.label_styles;
            for st in [&mut l.values, &mut l.categories, &mut l.legend].into_iter().flatten() {
                self.paint(&mut st.fill);
                self.paint(&mut st.stroke);
                if let Some(s) = &mut st.style_name {
                    self.name(Res::CharStyle, s);
                }
            }
            for pa in [&mut l.values_para, &mut l.categories_para, &mut l.legend_para].into_iter().flatten() {
                if let Some(s) = &mut pa.style_name {
                    self.name(Res::ParaStyle, s);
                }
                // A graph draws its labels again from the paragraph attributes it keeps for them.
                if let Some(to) = pa.kinsoku_set.as_deref().and_then(|set| self.kinsoku.get(set)) {
                    pa.kinsoku_set = to.clone();
                }
            }
            for r in [&mut l.values_rows, &mut l.categories_rows, &mut l.legend_rows, &mut l.axis_rows, &mut l.ring_rows].into_iter().flatten() {
                r.paint.fill.iter_mut().chain(r.paint.stroke.iter_mut()).for_each(|p| self.paint(p));
            }
        }
        match &mut n.kind {
            NodeKind::Text(t) => {
                if let Some(ap) = &mut t.type_path_paint {
                    self.appearance(ap);
                }
                for r in &mut t.runs {
                    self.paint(&mut r.style.fill);
                    self.paint(&mut r.style.stroke);
                    if let Some(s) = &mut r.style.style_name {
                        self.name(Res::CharStyle, s);
                    }
                    if let Some(inline) = &mut r.inline {
                        self.name(Res::Symbol, &mut inline.symbol);
                    }
                }
                // Lines break anew when a paragraph's set takes other characters or Hard, when a
                // family takes another name, which can set the type in another font, and when the
                // document's composite font of the family's name is another one.
                let mut relaid =
                    reset || (!self.redefined.is_empty() && t.runs.iter().any(|r| self.redefined.contains(&r.style.font_family.to_lowercase())));
                for pa in t.para_styles_mut() {
                    if let Some(s) = &mut pa.style_name {
                        self.name(Res::ParaStyle, s);
                    }
                    if let Some(set) = pa.kinsoku_set.as_deref()
                        && let Some(to) = self.kinsoku.get(set)
                    {
                        relaid |= to.as_deref().is_none_or(|to| kinsoku_chars(to) != kinsoku_chars(set));
                        pa.kinsoku_set = to.clone();
                    }
                }
                if relaid {
                    refresh_bounds(t);
                }
                if let Some(fonts) = &mut t.file_fonts {
                    fonts.map_keys(|key| self.name(Res::Image, key));
                }
            }
            NodeKind::Image(im) => {
                if let Some(link) = im.link.as_mut() {
                    self.image_plate_names(&im.key, &mut link.plate_names, &link.absent_plates);
                    link.absent_plates.retain(|from| link.plate_names.contains_key(from));
                }
                self.name(Res::Image, &mut im.key);
            }
            NodeKind::PlacedDocument(pl) => self.name(Res::Image, &mut pl.key),
            NodeKind::SymbolInstance { symbol, .. } => self.name(Res::Symbol, symbol),
            NodeKind::Mesh(m) => {
                for q in m.points.iter_mut().filter(|q| q.swatch.is_some()) {
                    let mut p = q.paint();
                    self.paint(&mut p);
                    q.set_paint(&p);
                }
            }
            _ => {}
        }
        for c in n.children_mut().into_iter().flatten() {
            self.links(Arc::make_mut(c), masks);
        }
    }
}

/// The art of the opacity masks that one pass of [`Relink::node`] has changed, by the step that changed it.
#[derive(Default)]
pub(super) struct RelinkedMasks {
    named: ChangedMasks,
    linked: ChangedMasks,
    shaded: crate::cmd::graph::RestoredMasks,
}

/// The characters and sequences of Kinsoku set `s`, without its name.
fn kinsoku_chars(s: &KinsokuSet) -> (&[char], &[char], &[char], &[String]) {
    (&s.cannot_start, &s.cannot_end, &s.hanging, &s.inseparable)
}

/// Is `ours` (a document definition's art) the art of `theirs` (a pasted one's) once that is
/// relinked by `r`, whatever ids the objects of each have ([`same_definition`])? Graphic style links
/// don't count: they are relinked last.
fn same_art(r: &Relink, ours: &[Arc<Node>], theirs: &[Arc<Node>]) -> bool {
    same_relinked(r, ours, theirs, same_definition)
}

/// Compares the art of two definitions.
type SameArt = fn(&[Arc<Node>], &[Arc<Node>]) -> bool;

/// Is `ours` the same by `same` as `theirs` relinked by `r`, both without their graphic style links?
fn same_relinked(r: &Relink, ours: &[Arc<Node>], theirs: &[Arc<Node>], same: SameArt) -> bool {
    let relinked = |r: &Relink, art: &[Arc<Node>]| -> Vec<Arc<Node>> {
        let mut masks = RelinkedMasks::default();
        art.iter()
            .map(|n| {
                let mut n = (**n).clone();
                r.node(&mut n, &mut masks);
                Arc::new(n)
            })
            .collect()
    };
    ours.len() == theirs.len() && same(&relinked(&Relink::default(), ours), &relinked(r, theirs))
}

/// Art `art` of a definition of `d` with the names a paste into another document gives the sources of
/// its Template Repeaters ([`name_template_sources_in`]), to compare with copied art. `variants` is for `d`.
fn as_copied(d: &Document, variants: &VariantLookup, art: &Arc<Node>) -> Arc<Node> {
    let mut art = art.clone();
    name_template_sources_in(&mut art, &|name| variants.base(d, name));
    art
}

/// [`as_copied`] of each object of `art`.
fn all_as_copied(d: &Document, variants: &VariantLookup, art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    let mut art = art.to_vec();
    let mut masks = ChangedMasks::default();
    for a in &mut art {
        name_template_sources_in_with(a, &|name| variants.base(d, name), &mut masks);
    }
    art
}

/// Brush `b` of `d` with its art [`as_copied`].
fn brush_as_copied(d: &Document, variants: &VariantLookup, b: &Brush) -> Brush {
    let mut b = b.clone();
    let mut masks = ChangedMasks::default();
    b.art_mut().into_iter().for_each(|a| name_template_sources_with(a, &|name| variants.base(d, name), &mut masks));
    b
}

/// Is `ours` (a document symbol's art) the art a paste gives symbol art `theirs`: `redrawn`
/// ([`Clipboard::redrawn_art`]) when the paste draws its graphs again, else `theirs` relinked by `r`
/// ([`same_art`])?
fn same_symbol_art(r: &Relink, ours: &Arc<Node>, theirs: &Arc<Node>, redrawn: Option<&Redrawn>) -> bool {
    match redrawn {
        Some(redrawn) => same_redrawn(unstyled(ours), redrawn),
        None => same_art(r, std::slice::from_ref(ours), std::slice::from_ref(theirs)),
    }
}

/// `art` without its graphic style links, which are relinked last.
fn unstyled(art: &Node) -> Arc<Node> {
    let mut n = art.clone();
    Relink::default().links(&mut n, &mut ChangedMasks::default());
    Arc::new(n)
}

/// Are `a` and `b` the same art, whatever ids the objects of each have ([`ArtTrees::comparable`])? A
/// document gives the art of its definitions new ids when it is opened with ids its other objects
/// hold, and when art is copied into it or drawn again. Type that was not laid out yet is compared
/// as laying it out leaves it too ([`same_once_fitted`]): a definition the document took in is laid
/// out, and the library's own is not.
pub(in crate::cmd) fn same_but_ids(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    let same = |a: &[Arc<Node>], b: &[Arc<Node>]| {
        let comparable = |art: &[Arc<Node>]| ArtTrees::comparable(&[Arc::new(Node::group(vectorcraft_doc::NodeId(0), art.to_vec()))]);
        comparable(a).same(&comparable(b))
    };
    a.len() == b.len() && (same_art_exactly(a, b) || same(a, b) || same_once_fitted(a, b, same))
}

/// The art of a definition with its type measured and wrapped in the current fonts. An inline graphic
/// without a size takes the one `sizes` gives its symbol. Type keeps its shapes if the work limit is
/// exceeded or if the rebuilt shapes differ in count or wrap options.
fn wrapped_now(art: &[Arc<Node>], sizes: &HashMap<String, craft_geom::Rect>) -> Vec<Arc<Node>> {
    let mut now = Document::new(1.0, 1.0);
    now.patterns = vec![PatternDef::new("", art.to_vec())];
    let mut lacks_size = |t: &TextObject| t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| i.bounds.is_none());
    let mut size = |t: &mut TextObject| {
        for i in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
            i.bounds = i.bounds.or_else(|| sizes.get(&i.symbol).copied());
        }
    };
    each_text_in_trees(&mut now.patterns[0].art, &mut lacks_size, &mut size);
    remeasure_trees(&mut now.patterns[0].art);
    AddedWrap::new().resolve_sized(&mut now, |d, art| d.patterns.iter_mut().flat_map(|p| p.art.iter_mut()).for_each(art));
    std::mem::take(&mut now.patterns[0].art)
}

/// Are `a` and `b`, the art of two definitions with wrap objects, the same by `same` once both are
/// wrapped in the current fonts ([`wrapped_now`])? Layout runs only if the art matches after
/// removing the text fit and wrap outlines. An inline graphic without a size takes the size of
/// one showing the same symbol in the other art.
pub(in crate::cmd) fn same_wrapped_now(a: &[Arc<Node>], b: &[Arc<Node>], same: impl Fn(&[Arc<Node>], &[Arc<Node>]) -> bool) -> bool {
    let has_wrap = |art: &[Arc<Node>]| {
        let mut seen = HashSet::new();
        art.iter().any(|root| {
            let mut found = false;
            walk_with_masks_once(root, &mut seen, &mut |n| found |= n.extras().wrap.is_some());
            found
        })
    };
    if a.len() != b.len() || !has_wrap(a) || !has_wrap(b) {
        return false;
    }
    let unfitted = |art: &[Arc<Node>]| {
        let mut art = art.to_vec();
        each_text_in_trees(&mut art, &mut |_| true, &mut |t| {
            without_fit(t);
            for shape in &mut t.wrap {
                shape.path = Default::default();
                shape.member_ends.clear();
            }
        });
        art
    };
    if !same(&unfitted(a), &unfitted(b)) {
        return false;
    }
    let sizes = inline_sizes(a, b);
    same(&wrapped_now(a, &sizes), &wrapped_now(b, &sizes))
}

/// [`same_but_ids`] for the art of definitions, with the values that random Transform effects take by the ids
/// of their objects ([`settled_to_compare`]). A copy that got new ids has them as fixed values.
pub(in crate::cmd) fn same_definition(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    same_changed(a, b, |art| settled_to_compare(art, &|_| false))
}

/// Art that a paste draws graphs of again ([`Clipboard::redrawn_art`]).
struct Redrawn {
    art: Arc<Node>,
    /// The designs whose graphs are drawn again.
    designs: BTreeSet<String>,
}

/// [`same_definition`] for `ours` and art with graphs that are drawn again. The objects of such a graph get
/// other ids each time, so their values do not count, unless both have them fixed in the symbol sets
/// ([`with_settled_symbol_sets`]).
fn same_redrawn(ours: Arc<Node>, redrawn: &Redrawn) -> bool {
    let again = |g: &GraphSpec| redrawn.designs.iter().any(|name| vectorcraft_graph::draws_with(g, name));
    let (ours, art) = (&[ours], std::slice::from_ref(&redrawn.art));
    same_changed(ours, art, |art| settled_to_compare(art, &again))
        || same_changed(ours, art, |art| settled_to_compare(&with_settled_symbol_sets(art), &again))
}

/// [`same_definition`] for graph designs. A graph draws copies of a design with ids of their own, so the values
/// that the design's ids give do not count. A design copied from a file can have those of its symbol sets fixed.
fn same_design(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    same_changed(a, b, <[Arc<Node>]>::to_vec) || same_changed(a, b, with_settled_symbol_sets)
}

/// [`same_but_ids`] for what `change` makes of `a` and `b`: art with wrap objects is also the same once both are
/// wrapped in the fonts now ([`same_wrapped_now`]).
fn same_changed(a: &[Arc<Node>], b: &[Arc<Node>], change: impl Fn(&[Arc<Node>]) -> Vec<Arc<Node>>) -> bool {
    let same = |a: &[Arc<Node>], b: &[Arc<Node>]| same_but_ids(&change(a), &change(b));
    same(a, b) || same_wrapped_now(a, b, same)
}

/// Is `ours` (a document brush) brush `theirs` (a pasted one) once the art of that is relinked by
/// `r`, whatever ids the objects of each have, with the values that random Transform effects take by
/// the ids ([`settled_to_compare`])? Graphic style links don't count, as in [`same_art`].
fn same_brush(r: &Relink, ours: &Brush, theirs: &Brush) -> bool {
    let relinked = |r: &Relink, b: &Brush| {
        let mut b = b.clone();
        let mut masks = RelinkedMasks::default();
        b.art_mut().into_iter().for_each(|a| r.node(a, &mut masks));
        b.apart()
    };
    let ((ours, our_art), (theirs, their_art)) = (relinked(&Relink::default(), ours), relinked(r, theirs));
    let comparable = |art: &[Arc<Node>]| ArtTrees::comparable(&settled_to_compare(art, &|_| false));
    ours == theirs
        && our_art.len() == their_art.len()
        && (same_art_exactly(&our_art, &their_art) || comparable(&our_art).same(&comparable(&their_art)))
}

/// Relinks the art of the brushes `added` of `d`, the last ones that it stores, by `r`. The other entries stay as
/// they were read.
fn relink_brushes(d: &mut Document, added: &HashSet<String>, r: &Relink, masks: &mut RelinkedMasks) {
    if added.is_empty() {
        return;
    }
    let Some(stored) = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) else { return };
    let last = stored.iter_mut().rev().take(added.len());
    for raw in last.filter(|raw| raw.get("name").and_then(Value::as_str).is_some_and(|name| added.contains(name))) {
        let Ok(mut b) = Brush::from_json(raw.clone()) else { continue };
        b.art_mut().into_iter().for_each(|a| r.node(a, masks));
        if let Ok(v) = serde_json::to_value(&b) {
            *raw = v;
        }
    }
}

/// A character or paragraph style, symbol (with the Symbol Options copied with it), pattern or
/// brush to place
/// ([`Clipboard::import_used`]).
#[derive(Clone, Copy)]
enum Def<'c> {
    Style(Res, &'c TextStyleDef),
    Symbol(&'c Symbol, Option<&'c SymbolOptions>),
    Pattern(&'c PatternDef),
    Brush(&'c Brush),
}

impl<'c> Def<'c> {
    fn key(&self) -> (Res, &'c str) {
        match self {
            Def::Style(r, s) => (*r, &s.name),
            Def::Symbol(s, _) => (Res::Symbol, &s.name),
            Def::Pattern(p) => (Res::Pattern, &p.name),
            Def::Brush(b) => (Res::Brush, &b.name),
        }
    }

    /// Call `f` with each named resource it uses, including those a symbol's graphs draw with. What a
    /// tile's graphs draw with is in its art, and the document can have another design of the name.
    fn each_use(&self, resources: &Defs<'_>, f: &mut dyn FnMut(Res, &str)) {
        let mut g = |r: Ref<'_>| match r {
            Ref::Name(res, n) => f(res, n),
            Ref::PlacedBrush(_, n) => f(Res::Brush, n),
            Ref::Setting(_)
            | Ref::PaintedOutput
            | Ref::ImagePlates(..)
            | Ref::Swatch(..)
            | Ref::Style(_)
            | Ref::Family(_)
            | Ref::DimensionFamily(_)
            | Ref::Placed(..) => {}
        };
        match self {
            Def::Style(_, s) => {
                attrs_refs(&s.attrs, &mut g);
                attrs_refs(&s.char_attrs, &mut g);
            }
            Def::Symbol(s, _) => node_refs(&s.art, &mut g),
            Def::Pattern(p) => p.art.iter().for_each(|a| node_refs(a, &mut g)),
            Def::Brush(b) => b.art().into_iter().for_each(|a| node_refs(a, &mut g)),
        }
        if let Def::Symbol(s, _) = self {
            let names: Vec<String> = crate::cmd::graph::drawn_designs(&s.art).into_iter().collect();
            if !names.is_empty() {
                for (res, names) in designs_used(resources, &names).names {
                    for name in names {
                        f(res, &name);
                    }
                }
            }
        }
    }

    /// Is it the definition `d`, whose names are `held`, has under `name` after relinking and
    /// redrawing its graphs? Of several with that name it is the first, which the objects that use
    /// the name get.
    fn same_in(&self, d: &Document, held: &mut HeldNames, name: &str, clipboard: &Clipboard, out: &Imported) -> bool {
        let r = &out.relink;
        let Some(at) = held.list(d, self.key().0).first(name) else { return false };
        match self {
            Def::Style(res, s) => {
                let theirs = if *res == Res::CharStyle { &d.char_styles } else { &d.para_styles };
                let mut s = (*s).clone();
                r.style(&mut s);
                theirs.get(at).is_some_and(|x| same_def(*res == Res::ParaStyle, x, &s))
            }
            Def::Symbol(s, options) => d.symbols.get(at).is_some_and(|x| {
                options.is_none_or(|o| SymbolOptions::of(d, name) == *o) && clipboard.same_densities(d, [&*x.art], [&*s.art]) && {
                    let ours = as_copied(d, &out.variants, &x.art);
                    let redrawn = clipboard.redrawn_art(d, &s.art, false, out, false);
                    same_symbol_art(r, &ours, &s.art, redrawn.as_ref())
                        || clipboard.redrawn_art(d, &s.art, false, out, true).is_some_and(|art| same_symbol_art(r, &ours, &s.art, Some(&art)))
                }
            }),
            Def::Pattern(p) => d.patterns.get(at).is_some_and(|x| clipboard.same_pattern(d, x, p, false, out)),
            Def::Brush(b) => {
                let (library, _) = held.brush_library(d);
                let same = |x: &Brush| same_brush(r, &brush_as_copied(d, &out.variants, x), b) && clipboard.same_densities(d, x.art(), b.art());
                library.get(at).is_some_and(same)
            }
        }
    }

    /// The names of its kind in `d`, whose names are `held`, that are its name or a numbered copy of
    /// it, in the document's order.
    fn names_in(&self, d: &Document, held: &mut HeldNames) -> Vec<String> {
        let (res, name) = self.key();
        let mut at: Vec<usize> = held.list(d, res).candidates(name).collect();
        at.sort_unstable();
        let at = at.into_iter();
        match res {
            Res::CharStyle => at.filter_map(|i| d.char_styles.get(i)).map(|s| s.name.clone()).collect(),
            Res::ParaStyle => at.filter_map(|i| d.para_styles.get(i)).map(|s| s.name.clone()).collect(),
            Res::Symbol => at.filter_map(|i| d.symbols.get(i)).map(|s| s.name.clone()).collect(),
            Res::Brush => {
                let (library, _) = held.brush_library(d);
                at.filter_map(|i| library.get(i)).map(|b| b.name.clone()).collect()
            }
            _ => at.filter_map(|i| d.patterns.get(i)).map(|p| p.name.clone()).collect(),
        }
    }
}

/// `defs` in rounds: each round takes those that use none of the others left, in their order.
/// → (those, the rest, which use each other in a loop or use one that does, in their order)
fn use_order<'a>(defs: Vec<Def<'a>>, resources: &Defs<'_>) -> (Vec<Def<'a>>, Vec<Def<'a>>) {
    let uses = uses_of(&defs, resources);
    // The round of each definition; `None` for one in a loop or one that uses such a definition.
    let mut round: Vec<Option<usize>> = vec![None; defs.len()];
    // A group outside a loop holds one definition, and comes after the groups it uses.
    for (group, looped) in components(&uses) {
        for v in group.into_iter().filter(|_| !looped) {
            let r = uses[v].iter().try_fold(0, |r, &w| round.get(w).copied().flatten().map(|k| r.max(k + 1)));
            round[v] = r;
        }
    }
    let mut ready: Vec<(usize, usize)> = round.iter().enumerate().filter_map(|(i, r)| r.map(|r| (r, i))).collect();
    ready.sort_unstable();
    let order = ready.into_iter().filter_map(|(_, i)| defs.get(i).copied()).collect();
    let rest = defs.iter().zip(&round).filter(|(_, r)| r.is_none()).map(|(def, _)| *def).collect();
    (order, rest)
}

/// The positions in `defs` of the definitions each one uses, itself included.
fn uses_of(defs: &[Def<'_>], resources: &Defs<'_>) -> Vec<Vec<usize>> {
    let mut at: BTreeMap<(Res, &str), Vec<usize>> = BTreeMap::new();
    for (i, def) in defs.iter().enumerate() {
        at.entry(def.key()).or_default().push(i);
    }
    defs.iter()
        .map(|def| {
            let mut to = vec![];
            def.each_use(resources, &mut |res, n| to.extend(at.get(&(res, n)).into_iter().flatten()));
            to.sort_unstable();
            to.dedup();
            to
        })
        .collect()
}

/// `rest` ([`use_order`]'s definitions that use each other in a loop or use one that does) split
/// into its loops and the definitions outside a loop, each group after the groups it uses:
/// (positions in `rest`, in their order; true for a loop, definitions that use each other or one
/// that uses itself).
fn loop_groups(rest: &[Def<'_>], resources: &Defs<'_>) -> Vec<(Vec<usize>, bool)> {
    components(&uses_of(rest, resources))
}

/// The names in `d` that `looped` (a loop of definitions that use each other, [`loop_groups`])
/// all have at once, each the same after relinking with those names: each one's name or a
/// numbered copy of it. The names are picked one definition at a time, in order, and each
/// definition is compared as soon as the names of those it uses are picked, so a pick that does
/// not fit is dropped with every combination that follows from it. Patterns with the copied rectangles are
/// tried before ones that the document fitted to their art ([`copied_rectangles`]). Each of the two searches makes
/// at most 65,536 comparisons. `None` when no combination fits, or none was found within that many comparisons. `held`: the
/// names in `d`. The renames of `out` hold the names picked while the definitions are compared, and
/// are as they were afterwards.
fn names_of_loop(
    d: &Document,
    looped: &[Def<'_>],
    clipboard: &Clipboard,
    out: &mut Imported,
    resources: &Defs<'_>,
    held: &mut HeldNames,
) -> Option<Vec<String>> {
    let names: Vec<Vec<String>> = looped.iter().map(|def| def.names_in(d, held)).collect();
    if names.is_empty() || names.iter().any(Vec::is_empty) {
        return None;
    }
    // The definitions compared once the name at each position is picked.
    let mut compare_at: Vec<Vec<usize>> = vec![vec![]; looped.len()];
    for (i, uses) in uses_of(looped, resources).iter().enumerate() {
        compare_at[uses.iter().copied().fold(i, usize::max)].push(i);
    }
    let renamed = |(res, own): (Res, &str)| out.relink.renames.get(&res)?.get(own).cloned();
    let before: Vec<Option<String>> = looped.iter().map(|def| renamed(def.key())).collect();
    let mut found = None;
    if let Some(copied) = copied_rectangles(d, looped, &names) {
        found = fitting_names(d, looped, clipboard, out, held, &copied, &compare_at);
    }
    if found.is_none() {
        found = fitting_names(d, looped, clipboard, out, held, &names, &compare_at);
    }
    for (def, name) in looped.iter().zip(before) {
        let (res, own) = def.key();
        let Some(renames) = out.relink.renames.get_mut(&res) else { continue };
        match name {
            Some(name) => renames.insert(own.to_string(), name),
            None => renames.remove(own),
        };
        if renames.is_empty() {
            out.relink.renames.remove(&res);
        }
    }
    found
}

/// The `names` of the definitions of `looped`, of the patterns only those whose tile in `d` has the copied rectangle.
/// `None` when that leaves out no name, or every name of a pattern.
fn copied_rectangles(d: &Document, looped: &[Def<'_>], names: &[Vec<String>]) -> Option<Vec<Vec<String>>> {
    let tiles: HashMap<&str, _> = d.patterns.iter().map(|p| (p.name.as_str(), p.tile)).collect();
    let copied: Vec<Vec<String>> = looped
        .iter()
        .zip(names)
        .map(|(def, names)| match def {
            Def::Pattern(p) => names.iter().filter(|n| tiles.get(n.as_str()) == Some(&p.tile)).cloned().collect(),
            _ => names.clone(),
        })
        .collect();
    (copied.as_slice() != names && copied.iter().all(|n| !n.is_empty())).then_some(copied)
}

/// The first of the `names` of each definition of `looped` that fit together ([`names_of_loop`]). The
/// definitions of `compare_at[k]` are compared once the name at `k` is picked. Leaves the last names
/// picked in the renames of `out`.
fn fitting_names(
    d: &Document,
    looped: &[Def<'_>],
    clipboard: &Clipboard,
    out: &mut Imported,
    held: &mut HeldNames,
    names: &[Vec<String>],
    compare_at: &[Vec<usize>],
) -> Option<Vec<String>> {
    let (mut pick, mut budget, mut k) = (vec![0usize; looped.len()], 1usize << 16, 0);
    loop {
        let (res, own) = looped[k].key();
        out.relink.renames.entry(res).or_default().insert(own.to_string(), names[k][pick[k]].clone());
        let fits = compare_at[k].iter().all(|&i| {
            budget = budget.saturating_sub(1);
            looped[i].same_in(d, held, &names[i][pick[i]], clipboard, out)
        });
        if fits && k + 1 == looped.len() {
            return Some(names.iter().zip(&pick).map(|(l, &p)| l[p].clone()).collect());
        }
        if budget == 0 {
            return None;
        }
        if fits {
            k += 1;
            pick[k] = 0;
            continue;
        }
        // The next name at this position, or back to the position before.
        loop {
            pick[k] += 1;
            if pick[k] < names[k].len() {
                break;
            }
            k = k.checked_sub(1)?;
        }
    }
}

/// What pasting did to the document's resources (part of the paste result).
#[derive(Debug, Default)]
pub(crate) struct Imported {
    relink: Relink,
    /// Whether relinking can change a pasted copy: a resource has another name or color in the
    /// document, the objects link a graphic style, or [`Relink::template_names`] holds a name.
    relinks: bool,
    /// [`Clipboard::unformatted`]: the objects' own type keeps that family and takes its paints.
    unformatted: Option<Arc<PlainType>>,
    /// Resources added to the document (renamed ones included).
    pub added: usize,
    /// Swatch conflicts resolved by merging.
    pub merged: usize,
    /// `{kind, from, to}` for every resource the pasted objects now know under another name: added
    /// renamed, or a copy added renamed by an earlier paste. Swatches that repeat the name of an
    /// earlier one are listed too; the other resources that do are in [`Self::repeated`].
    pub renamed: Vec<Value>,
    /// The names in the document of the definitions that repeat the name of an earlier one, by that
    /// name, in their order.
    repeated: BTreeMap<(Res, String), VecDeque<String>>,
    /// File-font resources refused while binding pasted type, what of another app's art was merged or
    /// left out because it nested too deep where it was pasted, and Text Wrap shapes kept past the
    /// limit on that work.
    pub warnings: Vec<String>,
    /// The graph designs the pasted graphs draw with that the document has under the same name
    /// and that would draw them differently from their copied art. The document keeps its own
    /// design or adds one whose type wraps differently in the current fonts.
    pub kept_designs: BTreeSet<String>,
    /// Whether the pattern library's reuse check finds a different design after comparing both
    /// designs with their wrap shapes resolved in the current fonts.
    pub keeps_different_design: bool,
    /// The names of the symbols added to the document, whose art may hold graphs that draw with
    /// [`Self::kept_designs`].
    pub added_symbols: BTreeSet<String>,
    /// The added symbols whose graphs were drawn again ([`Self::lay_out_added`]), with the art they
    /// had before.
    pub redrawn_symbols: BTreeMap<String, Arc<Node>>,
    /// The names of the patterns added to the document.
    pub added_patterns: BTreeSet<String>,
    /// The names of the graph designs added to the document.
    pub added_designs: BTreeSet<String>,
    /// The global and spot colors that took the document's color (merged).
    merged_swatches: BTreeSet<String>,
    /// Whether a name [`SwatchChoices::reserving`] reserves changed the name a swatch or pattern
    /// came in under.
    pub reserved_named: bool,
    /// The document's symbols and variants while the import runs, told of each one it adds.
    variants: VariantLookup,
}

/// Whether type in `art`, opacity masks included, shows a symbol inline.
fn shows_inline(art: &Node) -> bool {
    let mut found = false;
    walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            found |= t.runs.iter().any(|r| r.inline.is_some());
        }
    });
    found
}

/// Wrap the type in the graph designs of `d` named in `added` that show a symbol inline, within `wrap`,
/// after they were measured. `unmeasured`: the art of each design of `d` before that. A design that takes
/// more than is left of `wrap` keeps its wrap shapes.
fn wrap_measured_designs(d: &mut Document, unmeasured: &[Arc<Node>], added: &BTreeSet<String>, wrap: &mut WrapRefreshBudget) {
    let mut masks = WrappedMasks::default();
    for (design, old) in d.graph_designs.iter_mut().zip(unmeasured) {
        if added.contains(&design.name)
            && shows_inline(&design.art)
            && let Ok(now) = masks.resolved(old, &design.art, wrap)
        {
            design.art = now;
        }
    }
}

/// Give the inline graphics in the art of the symbols, graph designs and patterns of `d` named in `added`
/// the sizes of their symbols, and wrap the type in the art that this changes again within `wrap`. Each
/// symbol, design or pattern that takes more than is left of it keeps its wrap shapes. The end of an edit
/// sizes and wraps type too (`refresh_inline_layout`), but refuses the edit when the art takes too much
/// work, so it must find these sizes in place.
fn size_inline_in(d: &mut Document, added: [&BTreeSet<String>; 3], wrap: &mut WrapRefreshBudget) {
    let [symbols, designs, patterns] = added;
    let in_symbols = d.symbols.iter().filter(|s| symbols.contains(&s.name)).map(|s| &s.art);
    let in_designs = d.graph_designs.iter().filter(|g| designs.contains(&g.name)).map(|g| &g.art);
    let in_patterns = d.patterns.iter().filter(|p| patterns.contains(&p.name)).flat_map(|p| p.art.iter());
    if !in_symbols.chain(in_designs).chain(in_patterns).any(|art| shows_inline(art)) {
        return;
    }
    // Type with new lines can give its symbol another size, which the inline graphics of it take.
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let sized = symbols_sized(d);
        let bounds = sized.inline_bounds();
        // An opacity mask that objects share is sized and wrapped once, and stays shared.
        let (mut sized_masks, mut wrapped_masks) = (ChangedMasks::default(), WrappedMasks::default());
        let mut size = |art: &mut Arc<Node>| bounds.resolve_tree_with(art, &mut refresh_bounds, &mut sized_masks);
        let mut wrapped = false;
        let symbols = d.symbols.iter_mut().filter(|s| symbols.contains(&s.name)).map(|s| &mut s.art);
        let designs = d.graph_designs.iter_mut().filter(|g| designs.contains(&g.name)).map(|g| &mut g.art);
        for art in symbols.chain(designs) {
            let old = Arc::clone(art);
            size(art);
            if let Ok(now) = wrapped_masks.resolved(&old, art, wrap) {
                wrapped |= !Arc::ptr_eq(&now, art);
                *art = now;
            }
        }
        for tile in d.patterns.iter_mut().filter(|p| patterns.contains(&p.name)) {
            let old = tile.art.clone();
            tile.art.iter_mut().for_each(&mut size);
            if let Ok(now) = wrapped_masks.resolved_tile(&old, &tile.art, wrap) {
                wrapped |= now.iter().zip(&tile.art).any(|(now, art)| !Arc::ptr_eq(now, art));
                tile.art = now;
            }
        }
        if !wrapped {
            return;
        }
    }
}

/// The symbols that the trees `roots` show, as instances or inline in type, opacity masks included,
/// and those that the art of these symbols in `d` shows, at any depth.
pub(in crate::cmd) fn symbols_shown<'a>(d: &'a Document, roots: impl Iterator<Item = &'a Node>) -> HashSet<&'a str> {
    fn shown_in<'a>(root: &'a Node, names: &mut Vec<&'a str>) {
        walk_with_masks_once(root, &mut HashSet::new(), &mut |n| match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => names.push(symbol),
            NodeKind::Text(t) => names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str())),
            _ => {}
        });
    }
    let mut todo = vec![];
    roots.for_each(|root| shown_in(root, &mut todo));
    let mut shown = HashSet::new();
    if todo.is_empty() {
        return shown;
    }
    let arts: HashMap<&str, &Node> = d.symbols.iter().map(|s| (s.name.as_str(), &*s.art)).collect();
    while let Some(name) = todo.pop() {
        if shown.insert(name)
            && let Some(art) = arts.get(name)
        {
            shown_in(art, &mut todo);
        }
    }
    shown
}

impl Imported {
    /// The names in the document of the resources of `kind` ("symbol") that it has under another name
    /// than their own, by their own. Of several resources with one name the first counts.
    pub(crate) fn names_of(&self, kind: &str) -> HashMap<&str, &str> {
        let mut names = HashMap::new();
        for r in self.renamed.iter().filter(|r| r["kind"] == kind) {
            if let (Some(from), Some(to)) = (r["from"].as_str(), r["to"].as_str()) {
                names.entry(from).or_insert(to);
            }
        }
        names
    }

    fn placed(&mut self, r: Res, from: &str, p: &Placed) {
        self.listed(r, from, p);
        if let Placed::Reused(to) | Placed::Renamed(to) = p {
            self.relink.renames.entry(r).or_default().insert(from.to_string(), to.clone());
        }
    }
    /// [`Self::placed`] for a resource that no object links to, as an earlier one has its name.
    fn listed(&mut self, r: Res, from: &str, p: &Placed) {
        if matches!(p, Placed::Added | Placed::Renamed(_)) {
            self.added += 1;
        }
        if let Placed::Reused(to) | Placed::Renamed(to) = p {
            self.renamed.push(json!({"kind": r.id(), "from": from, "to": to}));
        }
    }
    /// Lay out the type that came without its layout in the art of the symbols, patterns and graph
    /// designs this import added to `d`, in the composite fonts `d` has. Art read from a file has
    /// no layouts, and until it has, an instance's box, a tile's art and an inline graphic are
    /// measured by an estimate. The art `d` had already is left as it is. In the art of symbols and
    /// patterns, type that shows symbols inline is laid out as the edit ends
    /// ([`refresh_bounds_but_inline`]). Graphs in the added symbols that draw with a design the
    /// document kept, and with none this import added, are drawn again first. Resolve wrap in added
    /// symbols before measuring graph designs around symbols at their final sizes
    /// ([`symbols_sized`]). Then resolve wrap in the
    /// added designs, using the same work limit. Designs past the limit keep their saved wrap shapes
    /// and their measured inline sizes. Designs whose wrap changes are marked in [`Self::kept_designs`],
    /// and graphs in the added symbols and patterns that use those designs are drawn again here.
    /// Resolve wrap in added patterns after their graphs are drawn, and in the added symbols whose
    /// graphs draw with an added design, which is done twice only for a symbol that such a design
    /// shows. When some of that is past the limit, the inline graphics in the added art are sized here
    /// ([`size_inline_in`]), and each added design that shows one and fits in the work left for that is
    /// wrapped on its own ([`wrap_measured_designs`]).
    pub(crate) fn lay_out_added(&mut self, d: &mut Document, wrap: &mut AddedWrap) {
        if self.added_symbols.is_empty() && self.added_patterns.is_empty() && self.added_designs.is_empty() {
            return;
        }
        let _fonts = (!d.composite_fonts.is_empty()).then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        refresh_bounds_but_inline(d, |d, lay| {
            d.symbols.iter_mut().filter(|s| self.added_symbols.contains(&s.name)).for_each(|s| lay(&mut s.art));
            d.patterns.iter_mut().filter(|p| self.added_patterns.contains(&p.name)).flat_map(|p| p.art.iter_mut()).for_each(lay);
        });
        // Graphs that draw with an added design wait until it is measured, unless such a design shows
        // their symbol.
        let mut later = self.symbols_wrapped_after_designs(d);
        self.redraw_added_symbols(d, |s| !later.contains(&s.name));
        wrap.resolve(d, |d, art| {
            d.symbols.iter_mut().filter(|s| self.added_symbols.contains(&s.name) && !later.contains(&s.name)).for_each(|s| art(&mut s.art));
        });
        if wrap.warning.is_some() {
            // The designs are measured around these symbols at their final sizes.
            let now: BTreeSet<String> = self.added_symbols.difference(&later).cloned().collect();
            size_inline_in(d, [&now, &BTreeSet::new(), &BTreeSet::new()], &mut wrap.inline);
        }
        let unmeasured: Vec<Arc<Node>> = d.graph_designs.iter().map(|g| Arc::clone(&g.art)).collect();
        let sized = (!self.added_designs.is_empty() && !self.added_symbols.is_empty()).then(|| symbols_sized(d));
        let mut masks = ChangedMasks::default();
        for i in 0..d.graph_designs.len() {
            if self.added_designs.contains(&d.graph_designs[i].name) {
                let mut art = Arc::clone(&d.graph_designs[i].art);
                refresh_bounds_in_with(sized.as_ref().unwrap_or(d), &mut art, &mut masks);
                d.graph_designs[i].art = art;
            }
        }
        let measured: Vec<Arc<Node>> = d.graph_designs.iter().map(|g| Arc::clone(&g.art)).collect();
        wrap.resolve(d, |d, art| {
            d.graph_designs.iter_mut().filter(|g| self.added_designs.contains(&g.name)).for_each(|g| art(&mut g.art));
        });
        if wrap.warning.is_some() {
            wrap_measured_designs(d, &unmeasured, &self.added_designs, &mut wrap.inline);
        }
        let changed: BTreeSet<String> =
            d.graph_designs.iter().zip(&measured).filter(|(g, measured)| !Arc::ptr_eq(&g.art, measured)).map(|(g, _)| g.name.clone()).collect();
        self.kept_designs.extend(changed);
        // Of the symbols drawn again above, only those with a graph whose added design changed since.
        let since = d.graph_designs.iter().zip(&unmeasured).filter(|(g, before)| !Arc::ptr_eq(&g.art, before));
        let since: BTreeSet<String> = since.map(|(g, _)| g.name.clone()).collect();
        let drawn_again = self.redraw_added_symbols(d, |s| later.contains(&s.name) || !crate::cmd::graph::drawn_designs(&s.art).is_disjoint(&since));
        later.extend(drawn_again);
        wrap.resolve(d, |d, art| {
            d.symbols.iter_mut().filter(|s| later.contains(&s.name)).for_each(|s| art(&mut s.art));
        });
        self.redraw_added_patterns(d);
        wrap.resolve(d, |d, art| {
            d.patterns.iter_mut().filter(|p| self.added_patterns.contains(&p.name)).flat_map(|p| p.art.iter_mut()).for_each(art);
        });
        if wrap.warning.is_some() {
            size_inline_in(d, [&self.added_symbols, &self.added_designs, &self.added_patterns], &mut wrap.inline);
        }
        if let Some(warning) = wrap.note() {
            log::warn!("{warning}");
            self.warnings.push(warning.into());
        }
    }

    /// `d`, which this import has changed, with the art of its symbols as the paste leaves it, to
    /// measure the pasted copies `nodes` with before they go in: graphs in the art of the symbols `d`
    /// had are drawn with the designs added ([`Self::lay_out_added`] drew those of the added symbols),
    /// and type is laid out around the symbols it shows inline. The graphs in `nodes` are drawn with
    /// the designs `d` keeps, and the appearance changes of the instances in `nodes` follow the redrawn
    /// art, as they do once pasted.
    pub(super) fn settled<'a>(&self, d: &'a Document, nodes: &mut Vec<Node>) -> Cow<'a, Document> {
        let same_symbols = self.added_symbols.is_empty() && self.added_designs.is_empty();
        if same_symbols && self.kept_designs.is_empty() {
            return Cow::Borrowed(d);
        }
        let mut settled = d.clone();
        // Before the symbols, as the paste does: a design's cut copy is clipped to the size its
        // symbols have when the graph is drawn.
        for n in nodes.iter_mut() {
            crate::cmd::graph::redraw_detached(&mut settled, n, &self.kept_designs);
        }
        if same_symbols {
            return Cow::Owned(settled);
        }
        // On top of the copy's layers while they follow its redrawn symbols, which changes the
        // instances there.
        settled.layers.push(Arc::new(Node::group(vectorcraft_doc::NodeId(0), nodes.drain(..).map(Arc::new).collect())));
        for (name, old) in &self.redrawn_symbols {
            crate::cmd::symboledit::follow_art_change(&mut settled, name, old);
        }
        if !self.added_designs.is_empty() {
            let held: BTreeSet<String> = d.symbols.iter().map(|s| s.name.clone()).filter(|s| !self.added_symbols.contains(s)).collect();
            crate::cmd::graph::redraw_symbols_with_designs(&mut settled, &held, &self.added_designs);
        }
        if let Some(NodeKind::Group { children, .. }) = settled.layers.pop().map(|group| Arc::unwrap_or_clone(group).kind) {
            nodes.extend(children.into_iter().map(Arc::unwrap_or_clone));
        }
        Cow::Owned(symbols_sized(&settled))
    }

    /// The symbols this import added whose graphs draw with a design it added, but for those that
    /// the art of such a design shows.
    fn symbols_wrapped_after_designs(&self, d: &Document) -> BTreeSet<String> {
        if self.added_designs.is_empty() {
            return BTreeSet::new();
        }
        let shown = symbols_shown(d, d.graph_designs.iter().filter(|g| self.added_designs.contains(&g.name)).map(|g| &*g.art));
        d.symbols
            .iter()
            .filter(|s| self.added_symbols.contains(&s.name) && !shown.contains(s.name.as_str()))
            .filter(|s| !crate::cmd::graph::drawn_designs(&s.art).is_disjoint(&self.added_designs))
            .map(|s| s.name.clone())
            .collect()
    }

    /// Redraw graphs that draw with [`Self::kept_designs`] in the added symbols that `which` picks, keep
    /// the art the symbols had in [`Self::redrawn_symbols`], and give back their names.
    fn redraw_added_symbols(&mut self, d: &mut Document, which: impl Fn(&Symbol) -> bool) -> Vec<String> {
        if self.kept_designs.is_empty() {
            return vec![];
        }
        let symbols: BTreeSet<String> =
            d.symbols.iter().filter(|s| self.added_symbols.contains(&s.name) && which(s)).map(|s| s.name.clone()).collect();
        let redrawn = crate::cmd::graph::redraw_symbols_with_designs(d, &symbols, &self.kept_designs);
        let names = redrawn.iter().map(|(name, _)| name.clone()).collect();
        for (name, old) in redrawn {
            self.redrawn_symbols.entry(name).or_insert(old);
        }
        names
    }

    /// Redraw graphs in added tiles with the designs whose wrap or retained art changed. The tiles keep the
    /// rectangles they were copied with.
    fn redraw_added_patterns(&self, d: &mut Document) {
        crate::cmd::graph::redraw_patterns_with_designs(d, &self.kept_designs, |p| self.added_patterns.contains(&p.name));
    }

    /// Give the reply `out` of a command that adds resources from a library the warnings of the import, after its own:
    /// joined in `warning`, and one by one in `warningDetails`.
    pub(crate) fn warn(warnings: &[String], out: &mut Value) {
        if warnings.is_empty() {
            return;
        }
        let mut details = out["warningDetails"].as_array().cloned().unwrap_or_default();
        if details.is_empty() {
            details.extend(out["warning"].as_str().map(Value::from));
        }
        details.extend(warnings.iter().map(|warning| json!(warning)));
        out["warning"] = json!(details.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
        out["warningDetails"] = json!(details);
    }

    /// Point a pasted copy at the document's resources. A pie's legend labels in wedges that now show a color of the
    /// other darkness take the contrast a redraw sets there. Graph labels pasted without formatting take the default black
    /// or white of `d`'s color mode, and other type the paints of `d`'s Normal styles. Fonts the copy carries are bound to
    /// the faces `d` holds.
    pub(crate) fn apply(&mut self, n: &mut Node, d: &Document) {
        self.apply_with(n, d, &mut RelinkedMasks::default());
    }

    /// [`Self::apply`] for one of several copies, with `masks` for all of them: the copies go on sharing the opacity
    /// masks they share.
    pub(super) fn apply_with(&mut self, n: &mut Node, d: &Document, masks: &mut RelinkedMasks) {
        let plain = self.unformatted.as_deref();
        if self.relinks {
            if let Some(plain) = plain {
                swap_reset_family(n, plain, true);
            }
            self.relink.node(n, masks);
            if let Some(plain) = plain {
                swap_reset_family(n, plain, false);
            }
        }
        if let Some(plain) = plain {
            crate::cmd::graph::plain_type_colors(n, d.color_mode, &|t| plain.paint(t));
        }
        for note in vectorcraft_text::FontDb::global().bind_node_file_fonts(n, &|key| d.images.get(key)) {
            if !self.warnings.contains(&note) {
                self.warnings.push(note);
            }
        }
    }
}

/// [`Clipboard::shared_definition_masks`] of a clipboard with these objects and definitions.
pub(super) fn shared_definition_masks(nodes: &[Node], symbols: &[Symbol], patterns: &[PatternDef], graph_designs: &[GraphDesign]) -> usize {
    let art = symbols.iter().map(|s| &s.art).chain(patterns.iter().flat_map(|p| &p.art)).chain(graph_designs.iter().map(|g| &g.art));
    let all = crate::cmd::object::shared_mask_objects(nodes.iter().chain(art.map(|a| &**a)));
    all.saturating_sub(crate::cmd::object::shared_mask_objects(nodes))
}

/// Copies objects painted with the resources of one document, with what each uses ([`Clipboard::gather`]).
/// All gathers share the resource indexes read from the document.
pub(crate) struct Gatherer<'a> {
    src: &'a Document,
    defs: Defs<'a>,
}

impl<'a> Gatherer<'a> {
    /// For document `src`, whose brush library goes into `brushes` when a brush is used.
    pub(crate) fn of(src: &'a Document, brushes: &'a OnceCell<Vec<Brush>>) -> Self {
        Self { src, defs: Defs::of(src, brushes) }
    }

    /// The document.
    pub(crate) fn source(&self) -> &'a Document {
        self.src
    }

    /// Pattern `name` of the document, as [`Document::pattern`] finds it.
    pub(crate) fn pattern(&self, name: &str) -> Option<&'a PatternDef> {
        named(&self.defs.index.patterns, self.defs.patterns, |p| &p.name, name).next()
    }

    /// [`Clipboard::gather`] for `nodes` of the document.
    pub(crate) fn gather(&self, nodes: Vec<Node>) -> Clipboard {
        let shared_mask_objects = crate::cmd::object::shared_mask_objects(&nodes);
        let used = Used::of(&self.defs, &nodes);
        let clip = Clipboard { shared_mask_objects, ..Clipboard::with_used(self.src, &used, &self.defs, nodes) };
        if clip.check_document_masks().is_err() { clip } else { Session::resolve_clipboard_fonts(self.src, clip) }
    }
}

impl Clipboard {
    /// `nodes` (from `src`) and the resources of `src` they use. The type in them that still has a
    /// font name as the file of `src` gave it gets its font here ([`Session::resolve_clipboard_fonts`]);
    /// `src` keeps the name. Nodes that share too large an opacity mask, or use a definition whose
    /// objects do, keep the stored names too ([`Self::check_document_masks`]): finding the fonts copies the
    /// mask of each object.
    pub(crate) fn gather(src: &Document, nodes: Vec<Node>) -> Self {
        let library = OnceCell::new();
        let gatherer = Gatherer::of(src, &library);
        gatherer.gather(nodes)
    }

    /// `nodes` and the resources they use, with their font names as stored in `src`.
    pub(super) fn gather_resources(src: &Document, nodes: Vec<Node>) -> Self {
        let library = OnceCell::new();
        let defs = Defs::of(src, &library);
        Self::with_used(src, &Used::of(&defs, &nodes), &defs, nodes)
    }

    /// [`Self::gather`] for `src` with its placed files mounted and their brushes named
    /// ([`Document::with_placed_art`], [`vectorcraft_brush::with_placed_brushes`]), and the art of the
    /// placed files that `nodes` and those resources use: the art of each placed document still held
    /// as an object, as `written` gives it, and that of each brush of a placed file. The resources
    /// that art uses are gathered too.
    pub(crate) fn gather_with_placed(src: &Document, nodes: Vec<Node>, written: &dyn Fn(&Node) -> Option<Node>) -> (Self, Vec<Arc<Node>>) {
        let library = OnceCell::new();
        let defs = Defs { placed: Some(PlacedArt { doc: src, written }), ..Defs::of(src, &library) };
        let mut used = Used::of(&defs, &nodes);
        let art = std::mem::take(&mut used.placed_art);
        (Self::with_used(src, &used, &Defs { placed: None, ..defs }, nodes), art)
    }

    /// `nodes` and the resources of `src` that `used` names. `defs`: the definitions of `src`
    /// ([`Defs::of`]).
    fn with_used(src: &Document, used: &Used, defs: &Defs<'_>, nodes: Vec<Node>) -> Self {
        let ix = &defs.index;
        let names = |r: Res| used.names.get(&r);
        // The brush library is read only when a brush is used.
        let library: &[Brush] = if names(Res::Brush).is_some() { defs.brushes.get() } else { &[] };
        let brushes: Vec<Brush> = picked(&ix.brushes, library, |b| &b.name, names(Res::Brush));
        let mut frames = std::collections::HashSet::new();
        if !src.text_threads.is_empty() {
            for node in &nodes {
                node.walk(&mut |node| {
                    if matches!(node.kind, NodeKind::Text(_)) {
                        frames.insert(node.id);
                    }
                });
            }
        }
        // The swatches of the Normal styles stay apart from those a paste brings.
        let (normal, under) = defs.normal(src);
        let swatches = under.swatches(defs).into_iter().filter(|w| !used.carries(w)).cloned().collect();
        let normal_type = super::NormalType { swatches, ..normal.clone() };
        let symbols: Vec<Symbol> = picked(&ix.symbols, defs.symbols, |s| &s.name, names(Res::Symbol));
        let variant = |s: &Symbol| Some((s.name.clone(), (*ix.variants.variant(src, &s.name)?).clone()));
        let patterns: Vec<PatternDef> = picked(&ix.patterns, defs.patterns, |p| &p.name, names(Res::Pattern));
        let graph_designs: Vec<GraphDesign> = picked(&ix.graph_designs, defs.graph_designs, |g| &g.name, names(Res::GraphDesign));
        let stored = symbols.iter().map(|s| &s.art).chain(patterns.iter().flat_map(|p| &p.art)).chain(graph_designs.iter().map(|g| &g.art));
        let stored_set_densities = src.set_densities_in(stored.map(|art| &**art).chain(brushes.iter().flat_map(Brush::art)));
        Self {
            shared_definition_masks: shared_definition_masks(&nodes, &symbols, &patterns, &graph_designs),
            composite_fonts: used.composite_fonts_from(src),
            images: names(Res::Image).into_iter().flatten().filter_map(|k| Some((k.clone(), src.images.get(k)?.clone()))).collect(),
            symbol_options: symbols.iter().map(|s| (s.name.clone(), SymbolOptions::of(src, &s.name))).collect(),
            symbol_variants: symbols.iter().filter_map(variant).collect(),
            symbols,
            patterns,
            swatches: used.swatches(defs).into_iter().cloned().collect(),
            tint_sources: names(Res::Swatch).into_iter().flatten().filter_map(|n| Some((n.clone(), *src.tint_sources.get(n)?))).collect(),
            graphic_styles: used.graphic_styles(defs),
            char_styles: picked(&ix.char_styles, defs.char_styles, |s| &s.name, names(Res::CharStyle)),
            para_styles: picked(&ix.para_styles, defs.para_styles, |s| &s.name, names(Res::ParaStyle)),
            normal_type,
            brushes,
            graph_designs,
            set_densities: src.set_densities_of(&nodes),
            stored_set_densities,
            units: src.units,
            dont_fill_open_paths: src.setup.dont_fill_open_paths,
            source_settings: super::SourceSettings::of(src),
            text_threads: src.text_threads.iter().filter(|thread| thread.len() > 1 && thread.iter().all(|id| frames.contains(id))).cloned().collect(),
            nodes,
            ..Default::default()
        }
    }

    /// Select the source composite fonts used by the clipboard's current art and resources.
    pub(crate) fn refresh_composite_fonts_from(&mut self, src: &Document) {
        if !src.composite_fonts.is_empty() {
            let used = Used::of(&self.defs(&self.graph_designs), &self.nodes);
            self.composite_fonts = used.composite_fonts_from(src);
        }
    }

    /// The resources the objects use now (Paste without Formatting leaves text styles behind),
    /// pasted into `d`: the art of a graph design `d` has under the same name is not followed, as
    /// `d` keeps its own design.
    pub(super) fn used(&self, d: &Document) -> Used {
        let designs: Vec<GraphDesign> = self.graph_designs.iter().filter(|g| !d.graph_designs.iter().any(|x| x.name == g.name)).cloned().collect();
        let Some(plain) = self.unformatted.as_deref() else { return Used::of(&self.defs(&designs), &self.nodes) };
        let mut nodes = self.nodes.clone();
        nodes.iter_mut().for_each(|n| swap_reset_family(n, plain, true));
        Used::of(&self.defs(&designs), &nodes)
    }

    /// This clipboard without the definitions that can hold colors and that its objects do not use.
    pub(super) fn only_used(mut self) -> Self {
        let used = Used::of(&self.defs(&self.graph_designs), &self.nodes);
        self.symbols.retain(|s| used.has(Res::Symbol, &s.name));
        self.patterns.retain(|p| used.has(Res::Pattern, &p.name));
        self.swatches.retain(|w| used.carries(w));
        self.graphic_styles.retain(|g| used.styles.contains(&g.id));
        self.char_styles.retain(|s| used.has(Res::CharStyle, &s.name));
        self.para_styles.retain(|s| used.has(Res::ParaStyle, &s.name));
        self.brushes.retain(|b| used.has(Res::Brush, &b.name));
        self.graph_designs.retain(|g| used.has(Res::GraphDesign, &g.name));
        self.shared_mask_objects = crate::cmd::object::shared_mask_objects(&self.nodes);
        self.shared_definition_masks = shared_definition_masks(&self.nodes, &self.symbols, &self.patterns, &self.graph_designs);
        self
    }

    /// The clipboard's definitions, with graph designs `designs`.
    fn defs<'a>(&'a self, designs: &'a [GraphDesign]) -> Defs<'a> {
        Defs {
            images: &self.images,
            swatches: self.swatches.iter().collect(),
            symbols: &self.symbols,
            patterns: &self.patterns,
            styles: &self.graphic_styles,
            char_styles: &self.char_styles,
            para_styles: &self.para_styles,
            brushes: Brushes::Ready(&self.brushes),
            graph_designs: designs,
            placed: None,
            index: DefIndex::default(),
        }
    }

    /// The global and spot swatches the objects use.
    fn used_bases(&self, used: &Used) -> Vec<&Swatch> {
        self.swatches.iter().filter(|w| is_base(w) && used.has(Res::Swatch, &w.name)).collect()
    }

    /// The used global and spot colours whose name `d` gives another one: (pasted, document).
    pub(super) fn conflicts<'a, 'd>(&'a self, d: &'d Document, used: &Used) -> Vec<(&'a Swatch, &'d Swatch)> {
        let bases = self.used_bases(used);
        let ours = d.swatches_named(bases.iter().map(|w| w.name.as_str()));
        bases.into_iter().filter_map(|w| Some((w, *ours.get(w.name.as_str())?))).filter(|(w, t)| self.conflict(d, w, t)).collect()
    }

    /// Does `t`, a swatch of `d`, give the name of `w`, a global or spot swatch here, another color?
    fn conflict(&self, d: &Document, w: &Swatch, t: &Swatch) -> bool {
        is_base(t) && (t.paint != w.paint || t.spot != w.spot || !tints_alike(d, t, self.tint_source_of(w)))
    }

    /// The RGB color that the tints of `w`, a swatch here, are mixed from ([`Document::own_ink`]).
    fn tint_source_of(&self, w: &Swatch) -> Option<Color> {
        let source = self.tint_sources.get(&w.name).filter(|_| w.spot && self.source_settings.color_mode == ColorMode::Cmyk)?;
        (w.paint.color() == Some(source.shown)).then_some(source.ink)
    }

    /// What links to `w`, a swatch here, show when they link to `own`, a swatch of `d`: its colors, and how the
    /// gradient stops follow that print the ink of `w` with process plates.
    fn shown_as(&self, d: &Document, w: &Swatch, own: &Swatch) -> Option<(InkColor, MixedStops)> {
        let ink = d.own_ink(own)?;
        let mixes = match MixedStops::of(w, own, ink) {
            MixedStops::Keep if !tints_alike(d, own, self.tint_source_of(w)) => MixedStops::Mix(ink),
            mixes => mixes,
        };
        Some((ink, mixes))
    }

    /// Add the resources the objects use to `d` (inside the paste's undo step) and work out how
    /// pasted copies relink to them. Each style, symbol, pattern and brush is placed after those it
    /// uses, as [`import_text_styles`] places them, so that a style that paints with a pattern added
    /// under a free name ("Dots 2") is compared and added with that name. An error, with `d`
    /// unchanged, when a pasted SVG filter finds no free name ([`Self::filter_links`]).
    /// `same_doc`: `d` is the document the objects were copied from. With colors converted for the
    /// paste ([`Self::colors_converted`]), its color-bearing resources are compared as another
    /// document's are, while its image blobs are still the document's own under their keys. The type
    /// in the art added is laid out ([`Imported::lay_out_added`]).
    pub(crate) fn import_into(&self, d: &mut Document, choices: &SwatchChoices, same_doc: bool) -> Result<Imported> {
        let mut out = self.try_import_into(d, choices, same_doc)?;
        out.lay_out_added(d, &mut AddedWrap::new());
        Ok(out)
    }

    /// [`Self::import_into`] for a copy that shows what the import would do: the type in the art
    /// added is not laid out. A copy that is kept has [`Imported::lay_out_added`] called on it.
    pub(crate) fn try_import_into(&self, d: &mut Document, choices: &SwatchChoices, same_doc: bool) -> Result<Imported> {
        self.try_import_with(d, choices, same_doc, &mut ImportCache::default())
    }

    /// [`Self::try_import_into`] for one of several imports into `d`, with the `cache` they share. After an
    /// error neither `d` nor `cache` can be used.
    pub(crate) fn try_import_with(&self, d: &mut Document, choices: &SwatchChoices, same_doc: bool, cache: &mut ImportCache) -> Result<Imported> {
        let used = self.used(d);
        self.import_used_with_images(d, &used, choices, same_doc && !self.colors_converted, same_doc, cache)
    }

    /// Give the objects' colors linked to a global or spot swatch whose conflict with `d`
    /// `choices` merge the color that swatch has in `d`, as pasting into `d` gives them (Paste
    /// without Formatting sets its pie legend labels' contrast from the wedge colors before it
    /// pastes). Nothing changes for the document the objects came from (`same_doc`).
    pub(crate) fn show_merged_colors(&mut self, d: &Document, choices: &SwatchChoices, same_doc: bool) {
        if same_doc {
            return;
        }
        let used = self.used(d);
        let bases = self.used_bases(&used);
        let ours = d.swatches_named(bases.iter().map(|w| w.name.as_str()));
        let mut seen = HashSet::new();
        // Links follow the first source base swatch of each name.
        let colors: BTreeMap<_, _> = bases
            .into_iter()
            .filter(|w| seen.insert(w.name.as_str()) && choices.of(&w.name) == SwatchChoice::Merge)
            .filter_map(|w| Some((w, *ours.get(w.name.as_str())?)))
            .filter(|(w, t)| self.conflict(d, w, t))
            .filter_map(|(w, t)| Some((w.name.clone(), self.shown_as(d, w, t)?)))
            .collect();
        if colors.is_empty() {
            return;
        }
        let relink = Relink { colors, keep_styles: true, color_mode: d.color_mode, ..Default::default() };
        let mut masks = RelinkedMasks::default();
        for n in &mut self.nodes {
            relink.node(n, &mut masks);
        }
    }

    /// [`Self::import_into`] for the resources `used` names. Each style, symbol, pattern and brush
    /// comes after the styles, symbols, patterns and brushes it uses ([`use_order`]), so that it is
    /// compared and relinked with their names here, and each loop of definitions that use each
    /// other is matched on its own ([`loop_groups`]). Pasted back into its own document
    /// (`same_doc`), each definition of a loop is the document's of its name.
    fn import_used(&self, d: &mut Document, used: &Used, choices: &SwatchChoices, same_doc: bool) -> Result<Imported> {
        let mut out = self.import_used_with_images(d, used, choices, same_doc, same_doc, &mut ImportCache::default())?;
        out.lay_out_added(d, &mut AddedWrap::new());
        Ok(out)
    }

    /// Gives the symbol sets in `art`, art of a definition that `d` takes from the clipboard, ids of their own
    /// in `d` and the Symbol Set Densities they had where they were copied. Another set of `d` can have their
    /// ids.
    fn own_symbol_sets(&self, d: &mut Document, art: &mut Arc<Node>) {
        if let Some(own) = d.with_own_symbol_sets(art, &self.stored_set_densities) {
            *art = Arc::new(own);
        }
    }

    /// [`Self::own_symbol_sets`] for the last symbol of `d`.
    fn own_last_symbol(&self, d: &mut Document) {
        let Some(mut art) = d.symbols.last().map(|s| s.art.clone()) else { return };
        self.own_symbol_sets(d, &mut art);
        if let Some(s) = d.symbols.last_mut() {
            s.art = art;
        }
    }

    /// Whether the symbol sets in `ours`, art that `d` stores, have the Symbol Set Densities that those in
    /// `theirs`, the same art on the clipboard, had where they were copied.
    fn same_densities<'a>(&self, d: &Document, ours: impl IntoIterator<Item = &'a Node>, theirs: impl IntoIterator<Item = &'a Node>) -> bool {
        d.has_set_densities(ours.into_iter().zip(theirs), &self.stored_set_densities)
    }

    /// Gives pasted symbol `def`, which is now the last symbol of `d` under `name`, its options, symbol sets of
    /// its own, and, in the document it was copied from (`same_doc`), its link to its base symbol.
    fn finish_symbol(
        &self,
        d: &mut Document,
        (def, options): (&Symbol, Option<&SymbolOptions>),
        name: &str,
        same_doc: bool,
        Imported { relink, variants, .. }: &mut Imported,
    ) {
        if let Some(o) = options {
            o.give(d, name);
        }
        // Its base symbol is this document's own, while the document still has it as a
        // dynamic symbol with the replaced objects in their places. The replacements
        // take the names their symbols, which are placed before it, have here.
        let linked = self.symbol_variants.get(&def.name).filter(|_| same_doc).cloned().map(|mut v| {
            v.swaps.iter_mut().for_each(|swap| swap.symbol = relink.renamed(Res::Symbol, &swap.symbol));
            v
        });
        self.own_last_symbol(d);
        variants.added(d);
        if let Some(v) = linked.filter(|v| variants.holds(d, &def.art, v)) {
            variants.set(d, name, Some(&v));
        }
    }

    /// Fails when `d` would keep more than [`GraphDesign::MAX`] graph designs with those `used` names.
    fn check_added_graph_designs(&self, d: &Document, used: &Used) -> Result<()> {
        let held = |name: &str| d.graph_designs.iter().any(|x| x.name == name);
        let new_designs = self.graph_designs.iter().filter(|g| used.has(Res::GraphDesign, &g.name) && !held(&g.name)).count();
        if new_designs > 0 && d.graph_designs.len().saturating_add(new_designs) > GraphDesign::MAX {
            return Err(EngineError::Other(format!("a document keeps at most {} graph designs", GraphDesign::MAX)));
        }
        Ok(())
    }

    /// [`Self::import_used`], with the image blobs matched as those of the document they came
    /// from when `same_doc_images`, and with what other imports into `d` have read of it.
    fn import_used_with_images(
        &self,
        d: &mut Document,
        used: &Used,
        choices: &SwatchChoices,
        same_doc: bool,
        same_doc_images: bool,
        cache: &mut ImportCache,
    ) -> Result<Imported> {
        self.check_added_masks(d, same_doc)?;
        let mut out = Imported { unformatted: self.unformatted.clone(), variants: std::mem::take(&mut cache.variants), ..Imported::default() };
        // The symbols and patterns added go after these.
        let (had_symbols, had_patterns) = (d.symbols.len(), d.patterns.len());
        out.relink.color_mode = d.color_mode;
        out.relink.filters = self.filter_links(d, same_doc)?;
        out.relink.template_names = self.symbol_variants.iter().map(|(name, v)| (name.clone(), v.of.clone())).collect();
        self.check_added_graph_designs(d, used)?;
        if same_doc_images {
            self.restore_composite_fonts(d, used, same_doc, &mut out)?;
            out.relink.redefined = self.redefined_families(d, used);
        } else {
            self.import_composite_fonts(d, used, false, &mut out)?;
        }
        // Art that is measured or drawn again below is set in the composite fonts `d` has now.
        let _fonts = (!d.composite_fonts.is_empty()).then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        self.import_swatches(d, used, choices, same_doc, &mut out, &mut cache.swatches);
        self.import_images(d, used, same_doc_images, &mut out)?;
        self.import_kinsoku_sets(d, used, same_doc, &mut out);
        let mut defs: Vec<Def<'_>> = vec![];
        for (r, list) in [(Res::CharStyle, &self.char_styles), (Res::ParaStyle, &self.para_styles)] {
            defs.extend(list.iter().filter(|s| used.has(r, &s.name)).map(|s| Def::Style(r, s)));
        }
        defs.extend(self.symbols.iter().filter(|s| used.has(Res::Symbol, &s.name)).map(|s| Def::Symbol(s, self.symbol_options.get(&s.name))));
        defs.extend(self.patterns.iter().filter(|p| used.has(Res::Pattern, &p.name)).map(Def::Pattern));
        defs.extend(self.brushes.iter().filter(|b| used.has(Res::Brush, &b.name)).map(Def::Brush));
        // Objects use the first of several definitions with one name. The others come in after all of
        // those, without taking the name from it.
        let mut named = BTreeSet::new();
        let (defs, repeats): (Vec<Def<'_>>, Vec<Def<'_>>) = defs.into_iter().partition(|def| named.insert(def.key()));
        // Groups to place in order; true for a loop of definitions that use each other.
        let resources = self.defs(&self.graph_designs);
        let (order, rest) = use_order(defs, &resources);
        let loops =
            loop_groups(&rest, &resources).into_iter().map(|(at, looped)| (at.into_iter().filter_map(|i| rest.get(i).copied()).collect(), looped));
        let groups: Vec<(Vec<Def<'_>>, bool)> = std::iter::once((order, false)).chain(loops).chain([(repeats, false)]).collect();
        // Styles (their colors relinked first), symbols, patterns and brushes (compared once
        // relinked, symbols with their options too). The styles, symbols, patterns and brushes
        // added are relinked at the end, when every new name and graphic style id is known: a loop
        // of uses may place one before a definition it uses.
        let (mut added_symbols, mut added_patterns, mut added_brushes, mut added_styles) = (HashSet::new(), HashSet::new(), HashSet::new(), vec![]);
        // Each definition, whether it is in a loop, and the loop it starts.
        let steps = groups
            .iter()
            .flat_map(|(group, looped)| group.iter().enumerate().map(move |(i, def)| (*def, *looped, (*looped && i == 0).then_some(group))));
        // In a loop the document does not have all at once, every definition uses one that is
        // added under a free name, so each one is added too.
        let mut fresh = false;
        // The names in the document of the loop being placed, when it has them all at once.
        let mut matched: BTreeMap<(Res, String), String> = BTreeMap::new();
        // The names placed so far.
        let mut placed = BTreeSet::new();
        for (def, looped, starts) in steps {
            fresh &= looped;
            if !looped {
                matched.clear();
            }
            // A loop of uses that the document has all at once is known under those names before
            // its definitions are compared. In its own document, each definition is the
            // document's of its name, as outside a loop.
            if let Some(group) = starts.filter(|_| !same_doc) {
                matched.clear();
                match names_of_loop(d, group, self, &mut out, &resources, &mut cache.held) {
                    Some(names) => {
                        for (def, name) in group.iter().zip(names) {
                            let (res, own) = def.key();
                            if own != name {
                                out.relink.renames.entry(res).or_default().insert(own.to_string(), name.clone());
                            }
                            matched.insert((res, own.to_string()), name);
                        }
                        fresh = false;
                    }
                    None => fresh = true,
                }
            }
            // A definition of such a loop is the document's under the name found for it.
            let (res, own) = def.key();
            let first = placed.insert((res, own));
            if let Some(name) = matched.get(&(res, own.to_string())) {
                let p = if name == own { Placed::Existing } else { Placed::Reused(name.clone()) };
                out.placed(res, own, &p);
                continue;
            }
            let p = match def {
                Def::Style(r, def) => {
                    let mut s = def.clone();
                    out.relink.style(&mut s);
                    let names = cache.held.list(d, r);
                    let theirs = if r == Res::CharStyle { &mut d.char_styles } else { &mut d.para_styles };
                    let p = place(theirs, names, &s, same_doc, |a, b| !fresh && same_def(r == Res::ParaStyle, a, b));
                    if let Some(name) = p.new_name(&def.name) {
                        added_styles.push((r, name, def));
                    }
                    p
                }
                Def::Symbol(def, options) => {
                    let names = cache.held.list(d, Res::Symbol);
                    let matched = if fresh { None } else { self.held_symbol(d, names, (def, options), same_doc, &out) };
                    let p = matched.unwrap_or_else(|| place(&mut d.symbols, names, def, same_doc, |_, _| false));
                    if let Some(name) = p.new_name(&def.name) {
                        self.finish_symbol(d, (def, options), &name, same_doc, &mut out);
                        added_symbols.insert(name);
                    }
                    p
                }
                Def::Pattern(def) => {
                    let names = cache.held.list(d, Res::Pattern);
                    let found = {
                        let matches = self.pattern_matcher(d, def, same_doc, &out);
                        // One with the incoming rectangle comes before one that the document fitted to its art.
                        let find = |same_tile: bool| {
                            let same = |x: &PatternDef| (x.tile == def.tile) == same_tile && matches(x);
                            names.find(&def.name, same_doc, |i| !fresh && d.patterns.get(i).is_some_and(same))
                        };
                        find(true).or_else(|| find(false))
                    };
                    let found = found.and_then(|i| d.patterns.get(i)).map(|x| Placed::found(&def.name, &x.name));
                    let p = found.unwrap_or_else(|| {
                        let swatches = cache.swatches.get_or_insert_with(|| SwatchIndex::of(d));
                        // Its swatch comes along under the same name, which skips the reserved swatch
                        // names too, except its own name when that is reserved for a swatch of it. A
                        // later pattern of the name is not the one the swatch paints with.
                        let skipped = Cell::new(false);
                        let ours = |w: &Swatch| matches!(&w.paint, Paint::Pattern { pattern, .. } if *pattern == def.name);
                        let name = names.free_name(&def.name, |n| {
                            let used = swatches.taken(n);
                            let held = !used && choices.reserved.get(n).is_some_and(|w| !first || n != def.name || !ours(w));
                            skipped.set(skipped.get() || held);
                            used || held
                        });
                        out.reserved_named |= skipped.get();
                        if skipped.get() {
                            // A number left for a swatch is free for an import that does not reserve it.
                            names.next.remove(&def.name);
                        }
                        names.push(&name);
                        let mut own = PatternDef { name: name.clone(), ..def.clone() };
                        // The objects of the tile get their ids together: a connector can be attached to a set
                        // beside it.
                        let mut tile = Arc::new(Node::group(vectorcraft_doc::NodeId(0), own.art));
                        self.own_symbol_sets(d, &mut tile);
                        own.art = tile.children().map(|art| art.to_vec()).unwrap_or_default();
                        add_pattern(d, own);
                        // The name is left to a swatch it is reserved for that places the pattern
                        // otherwise; the swatch the pattern comes with gets another.
                        let placed = choices.reserved.get(&name).is_some_and(|w| ours(w) && w.paint != pattern_paint(&def.name));
                        if placed && d.swatches.last().is_some_and(|w| w.name == name) {
                            let other = unique_name(&name, |n| n == name || swatches.taken(n) || choices.reserved.contains_key(n));
                            if let Some(w) = d.swatches.last_mut() {
                                w.name = other;
                            }
                        }
                        // A pattern that comes in under another name than the one reserved for its
                        // swatch, because a pattern has that name, keeps that name for its swatch
                        // when no swatch or color group uses it.
                        let own = first
                            && name != def.name
                            && !swatches.taken(&def.name)
                            && choices.reserved.get(&def.name).is_some_and(|w| w.paint == pattern_paint(&def.name));
                        if own && d.swatches.last().is_some_and(|w| w.name == name) {
                            if let Some(w) = d.swatches.last_mut() {
                                w.name = def.name.clone();
                            }
                            out.reserved_named = true;
                        }
                        // The pattern's swatch, under the name it has now.
                        if let Some(w) = d.swatches.last() {
                            swatches.note(&w.name, (0, d.swatches.len() - 1));
                        }
                        Placed::added(&def.name, name)
                    });
                    added_patterns.extend(p.new_name(&def.name));
                    p
                }
                Def::Brush(b) => {
                    let (lib, names) = cache.held.brush_library(d);
                    let r = &out.relink;
                    let p = place(lib, names, b, same_doc, |ours, theirs| {
                        !fresh && same_brush(r, &brush_as_copied(d, &out.variants, ours), theirs) && self.same_densities(d, ours.art(), theirs.art())
                    });
                    if let Some(name) = p.new_name(&b.name) {
                        // `place` put the brush at the end of `lib`.
                        if let Some(b) = lib.last_mut() {
                            b.own_symbol_sets(d, &self.stored_set_densities);
                        }
                        vectorcraft_brush::append(d, lib.last().map_or(&[], std::slice::from_ref));
                        added_brushes.insert(name);
                    }
                    p
                }
            };
            if first {
                out.placed(res, own, &p);
            } else {
                out.added += usize::from(p.new_name(own).is_some());
                let name = match p {
                    Placed::Existing | Placed::Added => own.to_string(),
                    Placed::Reused(name) | Placed::Renamed(name) => name,
                };
                out.repeated.entry((res, own.to_string())).or_default().push_back(name);
            }
        }
        // A source that draws a variant the document has linked to its symbol stays unnamed, so that
        // it follows the symbol's name.
        let mut names = std::mem::take(&mut out.relink.template_names);
        names.retain(|name, of| out.variants.base(d, &out.relink.renamed(Res::Symbol, name)) != Some(of.as_str()));
        out.relink.template_names = names;
        self.import_graphic_styles(d, used, same_doc, &mut out, &mut cache.styles);
        self.import_graph_designs(d, used, same_doc, &mut out)?;
        for (r, name, def) in added_styles {
            let at = cache.held.list(d, r).first(&name);
            let theirs = if r == Res::CharStyle { &mut d.char_styles } else { &mut d.para_styles };
            if let Some(s) = at.and_then(|i| theirs.get_mut(i)) {
                *s = TextStyleDef { name, ..def.clone() };
                out.relink.style(s);
            }
        }
        let mut masks = RelinkedMasks::default();
        for s in d.symbols.iter_mut().skip(had_symbols) {
            out.relink.node(Arc::make_mut(&mut s.art), &mut masks);
        }
        out.added_symbols = added_symbols.into_iter().collect();
        for p in d.patterns.iter_mut().skip(had_patterns) {
            for a in &mut p.art {
                out.relink.node(Arc::make_mut(a), &mut masks);
            }
        }
        out.added_patterns = added_patterns.into_iter().collect();
        relink_brushes(d, &added_brushes, &out.relink, &mut masks);
        if !added_brushes.is_empty() {
            cache.held.relinked_brushes(d, added_brushes.len());
        }
        cache.variants = std::mem::take(&mut out.variants);
        out.relinks = !(out.relink.renames.is_empty()
            && out.relink.filters.is_empty()
            && out.relink.styles.is_empty()
            && out.relink.colors.is_empty()
            && out.relink.kinsoku.is_empty()
            && out.relink.fonts.is_empty()
            && out.relink.redefined.is_empty()
            && out.relink.template_names.is_empty()
            && used.styles.is_empty());
        out.warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(d));
        Ok(out)
    }

    /// Add the composite fonts the objects' type and text styles name to `d`, by the rules placed
    /// art follows ([`plan_import`]): `d`'s own of the same name and definition is used, and one
    /// named like another font of `d` or an installed font takes `d`'s font of the same definition
    /// under another name, or comes in under a free name. A family that is no composite font here
    /// and is one in `d` takes another spelling that names the same installed font, or a free name
    /// when none is installed; with `keep_own`, only a part of a font that comes in does, and type
    /// draws in `d`'s font. An error, with `d` unchanged, when `d` has no room for them.
    fn import_composite_fonts(&self, d: &mut Document, used: &Used, keep_own: bool, out: &mut Imported) -> Result<()> {
        let fonts: Vec<CompositeFont> = self.composite_fonts.iter().filter(|f| used.families.contains(&f.name.to_lowercase())).cloned().collect();
        // With no fonts of its own, only a family that `d` defines needs another name.
        if fonts.is_empty() && !used.families.iter().any(|family| CompositeFont::named(&d.composite_fonts, family).is_some()) {
            return Ok(());
        }
        // The names as they are written, for the report.
        let written: Vec<String> = fonts.iter().chain(d.composite_fonts.iter()).map(|f| f.name.clone()).collect();
        let had = d.composite_fonts.len();
        let mut plan = plan_import(fonts, used.families.clone(), used.dimension_families.clone(), d, "edit.paste")?;
        if keep_own {
            plan.keep(&d.composite_fonts);
        }
        let combined = std::mem::take(&mut plan.combined);
        out.added += combined.len() - had;
        for (from, to) in plan.renamed() {
            let from = written.iter().find(|name| CompositeFont::same_name(name, from)).map_or(from, String::as_str);
            out.renamed.push(json!({"kind": "compositeFont", "from": from, "to": to}));
        }
        out.relink.fonts = plan;
        if combined.len() != had {
            d.composite_fonts = combined.into();
        }
        Ok(())
    }

    /// [`Self::import_composite_fonts`] for `d`, the document the objects were copied from: type
    /// keeps the composite fonts `d` has as they are now, and those taken out since the copy come
    /// back. With `same_doc`, the definitions `d` has are its own (their type is not pasted), so
    /// only the fonts of the objects and of the definitions `d` lacks come back.
    fn restore_composite_fonts(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported) -> Result<()> {
        let held = |fonts: &[CompositeFont], name: &str| CompositeFont::named(fonts, name).is_some();
        if self.composite_fonts.iter().all(|f| held(&d.composite_fonts, &f.name)) {
            return Ok(());
        }
        let own = same_doc.then(|| self.lacked_by(d).used(d));
        let used = own.as_ref().unwrap_or(used);
        let lacking = |families: &BTreeSet<String>| families.iter().filter(|f| !held(&d.composite_fonts, f)).cloned().collect();
        let wanted = Used { families: lacking(&used.families), dimension_families: lacking(&used.dimension_families), ..Used::default() };
        self.import_composite_fonts(d, &wanted, true, out)
    }

    /// The families of `used` (lowercased) that `d`, the document the objects were copied from, now
    /// defines as composite fonts otherwise than it did then, or defines only now. The copied
    /// type's saved measurements are not those of `d`'s font.
    fn redefined_families(&self, d: &Document, used: &Used) -> BTreeSet<String> {
        let redefined = |family: &&String| {
            CompositeFont::named(&d.composite_fonts, family).is_some_and(|now| CompositeFont::named(&self.composite_fonts, family) != Some(now))
        };
        used.families.iter().filter(redefined).cloned().collect()
    }

    /// The clipboard without the text styles, graphic styles, symbols, patterns and brushes that
    /// `d`, the document it was copied from, still has.
    fn lacked_by(&self, d: &Document) -> Self {
        fn drop_held<T, U>(list: &mut Vec<T>, name: impl Fn(&T) -> &str, held: &[U], held_name: impl Fn(&U) -> &str) {
            let held: HashSet<&str> = held.iter().map(held_name).collect();
            list.retain(|x| !held.contains(name(x)));
        }
        let mut clip = self.clone();
        drop_held(&mut clip.char_styles, |s| &s.name, &d.char_styles, |s| &s.name);
        drop_held(&mut clip.para_styles, |s| &s.name, &d.para_styles, |s| &s.name);
        drop_held(&mut clip.symbols, |s| &s.name, &d.symbols, |s| &s.name);
        drop_held(&mut clip.patterns, |p| &p.name, &d.patterns, |p| &p.name);
        let held: HashSet<u32> = d.graphic_styles.iter().map(|g| g.id).collect();
        clip.graphic_styles.retain(|g| !held.contains(&g.id));
        drop_held(&mut clip.graphic_styles, |g| &g.name, &d.graphic_styles, |g| &g.name);
        if !clip.brushes.is_empty() {
            drop_held(&mut clip.brushes, |b| &b.name, &vectorcraft_brush::library(d), |b| &b.name);
        }
        clip
    }

    /// Add the custom Kinsoku sets that the pasted paragraphs and the used paragraph styles hold
    /// to `d`'s sets, and record in [`Relink::kinsoku`] which set of `d` each one takes. A set
    /// takes `d`'s set of its name (in any case) when that has the same characters, or, pasted
    /// back into its own document, in any case; else a numbered copy of it ("Tight 2") with the
    /// same characters. Any other set is added under a free name that fits [`KINSOKU_NAME_MAX`]
    /// ([`unique_kinsoku_name`]), so editing `d`'s set of that name leaves the pasted paragraphs
    /// alone. When `d` already holds [`KINSOKU_SETS_MAX`] sets, or the pasted set's own name is
    /// longer than a name can be, the paragraphs and styles take Hard.
    fn import_kinsoku_sets(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported) {
        let mut found: Vec<KinsokuSet> = vec![];
        let mut seen: HashSet<KinsokuSet> = HashSet::new();
        let mut note = |set: &KinsokuSet| {
            if !seen.contains(set) {
                seen.insert(set.clone());
                found.push(set.clone());
            }
        };
        let mut masks = HashSet::new();
        let mut nodes = |n: &Node| {
            // Opacity-mask art included.
            walk_with_masks_once(n, &mut masks, &mut |m| {
                if let NodeKind::Text(t) = &m.kind {
                    t.para_styles().filter_map(|p| p.kinsoku_set.as_deref()).for_each(&mut note);
                }
                // The paragraph attributes a graph keeps for its labels.
                if let Some(spec) = m.extras().graph.as_deref() {
                    let l = &spec.label_styles;
                    [&l.values_para, &l.categories_para, &l.legend_para]
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p.kinsoku_set.as_deref())
                        .for_each(&mut note);
                }
            });
        };
        self.nodes.iter().for_each(&mut nodes);
        self.symbols.iter().filter(|s| used.has(Res::Symbol, &s.name)).for_each(|s| nodes(s.art.as_ref()));
        self.patterns.iter().filter(|p| used.has(Res::Pattern, &p.name)).flat_map(|p| p.art.iter()).for_each(|a| nodes(a.as_ref()));
        self.brushes.iter().filter(|b| used.has(Res::Brush, &b.name)).flat_map(Brush::art).for_each(&mut nodes);
        let styles = self.para_styles.iter().filter(|s| used.has(Res::ParaStyle, &s.name));
        for set in styles.filter_map(|s| s.attrs.get("kinsoku_set")).filter_map(|v| serde_json::from_value::<KinsokuSet>(v.clone()).ok()) {
            note(&set);
        }
        for set in found {
            let lower = set.name.to_lowercase();
            let mut copies: Vec<&KinsokuSet> =
                d.kinsoku_sets.iter().filter(|x| copy_of(&lower, &x.name.to_lowercase()) || kinsoku_copy_of(&set.name, &x.name)).collect();
            // The set of its name first.
            copies.sort_by_key(|x| !KinsokuSet::same_name(&x.name, &set.name));
            let own = copies.first().copied().filter(|x| same_doc && KinsokuSet::same_name(&x.name, &set.name));
            let to = match own.or_else(|| copies.iter().copied().find(|x| kinsoku_chars(x) == kinsoku_chars(&set))) {
                Some(x) => {
                    if !KinsokuSet::same_name(&x.name, &set.name) {
                        out.renamed.push(json!({"kind": "kinsokuSet", "from": set.name, "to": x.name}));
                    }
                    Some(Arc::new(x.clone()))
                }
                None => {
                    let name = unique_kinsoku_name(&set.name, &d.kinsoku_sets);
                    (d.kinsoku_sets.len() < KINSOKU_SETS_MAX && name.chars().count() <= KINSOKU_NAME_MAX).then(|| {
                        let added = KinsokuSet { name: name.clone(), ..set.clone() };
                        d.kinsoku_sets.push(added.clone());
                        out.added += 1;
                        if name != set.name {
                            out.renamed.push(json!({"kind": "kinsokuSet", "from": set.name, "to": name}));
                        }
                        Arc::new(added)
                    })
                }
            };
            if to.as_deref() != Some(&set) {
                out.relink.kinsoku.insert(set, to);
            }
        }
    }

    /// How the pasted SVG filter effects relink ([`Relink::filters`]). Each names the document's
    /// filter of its name; one that draws another definition than that filter takes the document's
    /// filter when pasted back into the document it came from, and elsewhere keeps its own under a
    /// name no filter or effect of the document gives, so editing or deleting the document's filter leaves it alone; an
    /// effect of the document that draws the same definition under a name no filter has gives that name. When that name would
    /// make the filter too long to draw, the free name is a shorter start of its name ("Shif"), else
    /// a free letter, digit or other printable ASCII character; the filter's id is always its name. An error when no free name fits.
    fn filter_links(&self, d: &Document, same_doc: bool) -> Result<BTreeMap<(String, String), (String, String)>> {
        let mut found = BTreeSet::new();
        for n in &self.nodes {
            node_filters(n, &mut found);
        }
        for s in &self.symbols {
            node_filters(&s.art, &mut found);
        }
        for a in self.patterns.iter().flat_map(|p| p.art.iter()) {
            node_filters(a, &mut found);
        }
        for a in self.brushes.iter().flat_map(Brush::art) {
            node_filters(a, &mut found);
        }
        // A design the document has under the same name stays its own, so its art here is not pasted.
        for g in self.graph_designs.iter().filter(|g| !d.graph_designs.iter().any(|x| x.name == g.name)) {
            node_filters(&g.art, &mut found);
        }
        for g in &self.graphic_styles {
            appearance_filters(&g.appearance, &mut found);
        }
        if found.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut taken: BTreeSet<String> = d.svg_filters.iter().map(|f| f.name.clone()).chain(found.iter().map(|(n, _)| n.clone())).collect();
        // The document's first filter of each name.
        let mut filters = HashMap::new();
        for f in &d.svg_filters {
            filters.entry(f.name.as_str()).or_insert(f);
        }
        let mut effects_read = false;
        // The filter effects of the document, by name and definition.
        let mut held_effects = BTreeSet::new();
        let mut links = BTreeMap::new();
        for (name, xml) in found {
            let Some(held) = filters.get(name.as_str()).copied().filter(|f| f.xml != xml.trim()) else { continue };
            let to = if same_doc {
                (name.clone(), held.xml.clone())
            } else {
                // The names the document's effects give are taken too, those whose filter was
                // deleted included: defining a filter of that name later changes every effect that
                // names it. They are read at the first rename only.
                if !effects_read {
                    effects_read = true;
                    for root in d.art_roots() {
                        node_filter_names(root, &mut taken);
                        node_filters(root, &mut held_effects);
                    }
                    for a in vectorcraft_brush::library(d).iter().flat_map(Brush::art) {
                        node_filter_names(a, &mut taken);
                        node_filters(a, &mut held_effects);
                    }
                    for g in &d.graphic_styles {
                        appearance_filter_names(&g.appearance, &mut taken);
                        appearance_filters(&g.appearance, &mut held_effects);
                    }
                }
                // An effect of the document that already draws this filter under a name no filter
                // of the document has (one pasted or loaded before) gives its name, so pasting or
                // loading the same filter again adds no other name.
                let earlier = held_effects.iter().find(|(n, x)| {
                    !filters.contains_key(n.as_str()) && vectorcraft_render::effects::svg_filter::with_id(&xml, n).is_some_and(|drawn| drawn == *x)
                });
                if let Some((n, x)) = earlier {
                    links.insert((name, xml), (n.clone(), x.clone()));
                    continue;
                }
                // Free names made from the starts of the name, longest first, then free letters and
                // digits, then other single printable ASCII characters: the first under which the
                // filter still draws.
                let mut ends: Vec<usize> = name.char_indices().map(|(i, _)| i).skip(1).collect();
                ends.push(name.len());
                let starts = ends.iter().rev().filter_map(|&end| name.get(..end).map(str::trim_end)).filter(|b| !b.is_empty());
                let shorter = starts.map(|b| unique_name(b, |n| taken.contains(n)));
                let single = ('a'..='z')
                    .chain('0'..='9')
                    .chain('A'..='Z')
                    .chain(('!'..='~').filter(|c| !c.is_ascii_alphanumeric()))
                    .map(String::from)
                    .filter(|n| !taken.contains(n));
                let renamed = shorter.chain(single).find_map(|new| {
                    let drawn = vectorcraft_render::effects::svg_filter::with_id(&xml, &new)
                        .filter(|x| vectorcraft_render::effects::svg_filter::check(x).is_ok_and(|id| id == new))?;
                    Some((new, drawn))
                });
                let Some((new, drawn)) = renamed else {
                    return Err(EngineError::Other(format!(
                        "the pasted SVG filter {name:?} draws differently from the document's filter of that name, and no free name fits it"
                    )));
                };
                taken.insert(new.clone());
                (new, drawn)
            };
            links.insert((name, xml), to);
        }
        Ok(links)
    }

    /// The art of the objects here and of the definitions that a paste into `d` can add. The document's
    /// own graph design of a name is always used, and pasted back into its own document (`same_doc`), so is
    /// its symbol, pattern or brush.
    fn art_to_add(&self, d: &Document, same_doc: bool) -> Vec<&Node> {
        let mut art: Vec<&Node> = self.nodes.iter().collect();
        let held: HashSet<&str> = d.graph_designs.iter().map(|g| g.name.as_str()).collect();
        art.extend(self.graph_designs.iter().filter(|g| !held.contains(g.name.as_str())).map(|g| &*g.art));
        let held: HashSet<&str> = d.symbols.iter().filter(|_| same_doc).map(|s| s.name.as_str()).collect();
        art.extend(self.symbols.iter().filter(|s| !held.contains(s.name.as_str())).map(|s| &*s.art));
        let held: HashSet<&str> = d.patterns.iter().filter(|_| same_doc).map(|p| p.name.as_str()).collect();
        art.extend(self.patterns.iter().filter(|p| !held.contains(p.name.as_str())).flat_map(|p| p.art.iter().map(|n| &**n)));
        let library = if same_doc && !self.brushes.is_empty() { vectorcraft_brush::library(d) } else { vec![] };
        let held: HashSet<&str> = library.iter().map(|b| b.name.as_str()).collect();
        art.extend(self.brushes.iter().filter(|b| !held.contains(b.name.as_str())).flat_map(Brush::art));
        art
    }

    /// Image blobs: a different blob under a key the document uses gets a new key. So does a placed file
    /// under a key that shows an equal file in another folder, or that no placed document shows and that
    /// stores another preview, when the file links to files ([`PastedFolders`]).
    fn import_images(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported) -> Result<()> {
        if self.images.is_empty() {
            return Ok(());
        }
        let mut folders = PastedFolders::of(d, self.art_to_add(d, same_doc && !self.colors_converted));
        let mut destination_mappings = BTreeMap::<String, BTreeSet<BTreeMap<String, String>>>::new();
        if !used.mapped_images.is_empty() {
            super::super::links::visit_plate_images(d, |im| {
                if let Some(link) = &im.link {
                    destination_mappings.entry(im.key.clone()).or_default().insert(link.plate_names.clone());
                }
            });
        }
        for (key, original) in self.images.iter().filter(|(k, _)| used.has(Res::Image, k)) {
            let names: BTreeMap<_, _> = original
                .spot_plates()
                .into_iter()
                .filter_map(|(from, _)| out.relink.renames.get(&Res::Swatch)?.get(&from).map(|to| (from, to.clone())))
                .collect();
            let rewritten = crate::cmd::links::rename_image_plates(original, &names).map_err(|reason| bad("edit.paste", reason))?;
            if rewritten.is_some() {
                out.relink.plate_names.insert(key.clone(), names);
            }
            let reuse_source = same_doc && rewritten.is_none();
            // A key with only the preview does not take the place of a whole file.
            let holds_as_much = |k: &&str| original.is_proxy() || d.images.get(*k).is_some_and(|held| !held.is_proxy());
            let of_folder = if reuse_source { folders.of_folder(key, image_copies(&d.images, key).filter(holds_as_much)) } else { BTreeSet::new() };
            let made_again = if reuse_source && of_folder.is_empty() { folders.made_again(d, key, original) } else { None };
            let blob = made_again.as_ref().or(rewritten.as_ref()).unwrap_or(original);
            let final_mappings: Option<BTreeSet<_>> = used.mapped_images.get(key).map(|maps| {
                maps.iter()
                    .map(|(names, absent)| {
                        let mut names = names.clone();
                        out.relink.image_plate_names(key, &mut names, absent);
                        names
                    })
                    .collect()
            });
            let reusable = |k: &str| (reuse_source && k == key.as_str()) || of_folder.contains(k) || d.images.get(k) == Some(blob);
            let apart = folders.apart(d, key, blob, image_copies(&d.images, key).filter(|&k| reusable(k)));
            let candidates = image_copies(&d.images, key)
                .filter(|k| !apart.contains(*k))
                .filter(|k| final_mappings.as_ref().is_none_or(|maps| destination_mappings.get(*k) == Some(maps)));
            let found = existing(key, candidates, reuse_source, reusable).or_else(|| {
                let content = folders.unnumbered(key)?;
                let equal: Vec<&str> = image_copies(&d.images, content).filter(|k| *k != key.as_str() && d.images.get(*k) == Some(blob)).collect();
                let apart = folders.apart(d, key, blob, equal.iter().copied());
                equal.into_iter().find(|k| !apart.contains(*k)).map(|k| Placed::found(key, k))
            });
            let p = found.unwrap_or_else(|| {
                let k = unique_name(key, |n| d.images.contains_key(n));
                d.images.insert(k.clone(), blob.clone());
                Placed::added(key, k)
            });
            let stored = match &p {
                Placed::Reused(k) | Placed::Renamed(k) => k,
                Placed::Existing | Placed::Added => key,
            };
            folders.go_in(key, stored, blob);
            out.placed(Res::Image, key, &p);
        }
        Ok(())
    }

    /// Global and spot colours (a name conflict merges or adds as `choices` say), then the tint
    /// swatches of the tints used and the gradient swatches.
    /// `index`: the swatches of `d`, read here when they have not been.
    fn import_swatches(
        &self,
        d: &mut Document,
        used: &Used,
        choices: &SwatchChoices,
        same_doc: bool,
        out: &mut Imported,
        index: &mut Option<SwatchIndex>,
    ) {
        let bases = self.used_bases(used);
        if bases.is_empty() && !self.swatches.iter().any(|w| used.carries(w)) {
            return;
        }
        let index = index.get_or_insert_with(|| SwatchIndex::of(d));
        // Plate-only names still occupy the incoming raster's namespace.
        let plate_names: BTreeSet<String> = self
            .images
            .iter()
            .filter(|(key, _)| used.has(Res::Image, key))
            .flat_map(|(_, blob)| blob.spot_plates().into_iter().map(|(name, _)| name))
            .chain(used.image_plates.iter().cloned())
            .collect();
        let orphaned: BTreeSet<_> = if plate_names.is_empty() {
            BTreeSet::new()
        } else {
            let (stored, linked) = super::super::links::document_plate_usage(d);
            stored.into_iter().flatten().map(|(name, _)| name).chain(linked).filter(|name| index.get(d, name).is_none()).collect()
        };
        let mut occupied = plate_names.clone();
        occupied.extend(orphaned.iter().cloned());
        for swatch in self.swatches.iter().filter(|w| used.carries(w)) {
            occupied.insert(swatch.name.clone());
        }
        let tints = bases.iter().filter_map(|w| Some((w.name.clone(), self.tint_source_of(w)?))).collect();
        let namespace = SwatchNames { plates: plate_names, occupied, orphaned, reserved: &choices.reserved, tints };
        // As [`Self::conflicts`] finds them.
        let conflict = |w: &Swatch| !same_doc && index.get(d, &w.name).is_some_and(|t| self.conflict(d, w, t));
        let conflicts: BTreeSet<String> = bases.iter().filter(|w| conflict(w)).map(|w| w.name.clone()).collect();
        // What links to a name that several swatches have follows the first of them. The others come in
        // without taking the name from it.
        let mut firsts: HashMap<&str, &Swatch> = HashMap::new();
        for w in self.swatches.iter().filter(|w| used.carries(w)) {
            firsts.entry(w.name.as_str()).or_insert(w);
        }
        let place = |out: &mut Imported, w: &Swatch, p: &Placed| {
            if firsts.get(w.name.as_str()).is_none_or(|first| std::ptr::eq(*first, w)) {
                out.placed(Res::Swatch, &w.name, p);
            } else {
                out.listed(Res::Swatch, &w.name, p);
            }
        };
        for w in &bases {
            let p = if conflicts.contains(&w.name) && choices.of(&w.name) == SwatchChoice::Merge {
                out.merged += 1;
                out.merged_swatches.insert(w.name.clone());
                if namespace.plates.contains(&w.name) && index.get(d, &w.name).is_some_and(|existing| !existing.spot) {
                    out.warnings.push(format!("the image plate `{}` uses the document's process swatch for separations", w.name));
                }
                Placed::Existing
            } else {
                let (p, reserved_named) = add_swatch(d, index, w, w, same_doc, &out.relink, &namespace);
                out.reserved_named |= reserved_named;
                p
            };
            // A swatch the paste adds brings the source of its tints.
            if let Some(name) = p.new_name(&w.name) {
                match self.tint_sources.get(&w.name) {
                    Some(source) => {
                        d.tint_sources.insert(name, *source);
                    }
                    None if d.tint_sources.contains_key(&name) => {
                        d.tint_sources.remove(&name);
                    }
                    None => {}
                }
            }
            place(out, w, &p);
        }
        // Linked colours show the document's swatch of their link.
        for w in &bases {
            let name = out.relink.renamed(Res::Swatch, &w.name);
            if let Some(shown) = index.get(d, &name).and_then(|own| self.shown_as(d, w, own)) {
                // Links to a name that several swatches have follow the first of them.
                out.relink.colors.entry(name).or_insert(shown);
            }
        }
        // Then the tint and gradient swatches, linked like the objects.
        for def in self.swatches.iter().filter(|w| !is_base(w) && used.carries(w)) {
            let mut w = def.clone();
            out.relink.paint(&mut w.paint);
            let (p, reserved_named) = add_swatch(d, index, &w, def, same_doc, &out.relink, &namespace);
            out.reserved_named |= reserved_named;
            place(out, def, &p);
        }
    }

    /// Graphic styles: in the source document by id, elsewhere by name and look. `index`: those of `d`,
    /// read here when they have not been.
    fn import_graphic_styles(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported, index: &mut Option<StyleIndex>) {
        for g in self.graphic_styles.iter().filter(|g| used.styles.contains(&g.id)) {
            let index = index.get_or_insert_with(|| StyleIndex::of(&d.graphic_styles));
            let mut new = g.clone();
            out.relink.appearance(&mut new.appearance);
            let own = if same_doc { index.ids.get(&g.id).copied() } else { None };
            // Objects follow the style's id, not its name.
            let same = |i: usize| d.graphic_styles.get(i).is_some_and(|x| x.same_look(&new));
            let i = match own.or_else(|| index.names.find(&g.name, same_doc, same)) {
                Some(i) => i,
                None => {
                    let name = index.names.free_name(&g.name, |_| false);
                    out.placed(Res::GraphicStyle, &g.name, &Placed::added(&g.name, name.clone()));
                    let id = index.next_id(d);
                    index.push(&name, id);
                    d.graphic_styles.push(GraphicStyle { name, id, ..new });
                    d.graphic_styles.len() - 1
                }
            };
            let id = match d.graphic_styles.get(i).map_or(0, |x| x.id) {
                0 => {
                    let id = index.next_id(d);
                    index.number(i, id);
                    if let Some(x) = d.graphic_styles.get_mut(i) {
                        x.id = id;
                    }
                    id
                }
                id => id,
            };
            out.relink.styles.insert(g.id, id);
        }
    }

    /// Does the art of the clipboard's graph design `name` use a resource that came in renamed, or a
    /// swatch that took the document's color, of those `out` has placed? Never in its own document.
    fn design_moved(&self, name: &str, same_doc: bool, out: &Imported) -> bool {
        if same_doc || (out.relink.renames.is_empty() && out.merged_swatches.is_empty() && out.relink.fonts.renamed().next().is_none()) {
            return false;
        }
        let uses = designs_used(&self.defs(&self.graph_designs), &[name.to_string()]);
        out.relink.renames.iter().any(|(r, names)| names.iter().any(|(from, to)| from != to && uses.has(*r, from)))
            || out.merged_swatches.iter().any(|w| uses.has(Res::Swatch, w))
            || out.relink.fonts.renamed().any(|(from, _)| uses.families.contains(from))
    }

    /// Whether design `ours` of document `d` would draw a pasted graph differently.
    /// With `as_drawn`, compare the saved wrap shapes. For reuse, compare the designs
    /// with their wrap shapes resolved in the current fonts.
    fn design_differs(&self, d: &Document, ours: &GraphDesign, same_doc: bool, out: &Imported, as_drawn: bool) -> bool {
        let copied = as_copied(d, &out.variants, &ours.art);
        self.graph_designs.iter().find(|g| g.name == ours.name).is_none_or(|g| {
            if as_drawn && self.rewrapped_designs.contains(&g.name) {
                return true;
            }
            let mut art = Arc::clone(&g.art);
            name_template_sources_in(&mut art, &|name| self.symbol_variants.get(name).map(|v| v.of.as_str()));
            let (a, b) = (std::slice::from_ref(&art), std::slice::from_ref(&copied));
            let same = if as_drawn { same_but_ids(a, b) } else { same_design(a, b) };
            !same
        }) || self.design_moved(&ours.name, same_doc, out)
    }

    /// The symbol of `d`, whose symbols' names are `names`, that pasted symbol `def` is: the one of its
    /// name or a numbered copy of it with the same options and art. A symbol whose graphs the paste
    /// draws again with the document's designs is the one that holds its art drawn that way (an earlier
    /// paste added it).
    fn held_symbol(
        &self,
        d: &Document,
        names: &NameList,
        (def, options): (&Symbol, Option<&SymbolOptions>),
        same_doc: bool,
        out: &Imported,
    ) -> Option<Placed> {
        // The document's symbol of its name and the numbered copies of it.
        let held: Vec<&Symbol> = names.candidates(&def.name).filter_map(|i| d.symbols.get(i)).collect();
        let theirs: HashMap<&str, SymbolOptions> = match options {
            Some(_) => held.iter().map(|s| (s.name.as_str(), SymbolOptions::of(d, &s.name))).collect(),
            None => HashMap::new(),
        };
        let compares = !held.is_empty() && !(same_doc && names.first(&def.name).is_some());
        let redrawn = compares.then(|| self.redrawn_art(d, &def.art, same_doc, out, false)).flatten();
        let ours: HashMap<&str, Arc<Node>> = held.iter().map(|s| (s.name.as_str(), as_copied(d, &out.variants, &s.art))).collect();
        let find = |redrawn: Option<&Redrawn>| {
            names.find(&def.name, same_doc, |i| {
                d.symbols.get(i).is_some_and(|s| {
                    options.is_none_or(|o| theirs.get(s.name.as_str()) == Some(o))
                        && ours.get(s.name.as_str()).is_some_and(|art| same_symbol_art(&out.relink, art, &def.art, redrawn))
                        && self.same_densities(d, [&*s.art], [&*def.art])
                })
            })
        };
        // A copy whose graphs redraw for their wrap shapes can also match a held symbol.
        let found = find(redrawn.as_ref()).or_else(|| {
            let art = compares.then(|| self.redrawn_art(d, &def.art, same_doc, out, true)).flatten()?;
            find(Some(&art))
        });
        found.and_then(|i| d.symbols.get(i)).map(|s| Placed::found(&def.name, &s.name))
    }

    /// Compare tile options and art with the designs the destination keeps.
    fn same_pattern(&self, d: &Document, ours: &PatternDef, theirs: &PatternDef, same_doc: bool, out: &Imported) -> bool {
        self.pattern_matcher(d, theirs, same_doc, out)(ours)
    }

    /// Whether the graphs of art `art` draw with the same designs in `d` once `out` has relinked them. False when a
    /// design `d` has under one of their names is another one, or one the clipboard has no design for.
    fn draws_alike(&self, d: &Document, art: &Node, same_doc: bool, out: &Imported) -> bool {
        crate::cmd::graph::drawn_designs(art).iter().all(|name| {
            let ours = d.graph_designs.iter().find(|g| g.name == *name);
            ours.is_none_or(|ours| {
                let theirs = || self.graph_designs.iter().find(|g| g.name == *name);
                let copied = || [as_copied(d, &out.variants, &ours.art)];
                !self.design_differs(d, ours, same_doc, out, false)
                    || theirs().is_some_and(|theirs| same_relinked(&out.relink, &copied(), std::slice::from_ref(&theirs.art), same_design))
            })
        })
    }

    /// Compare candidates with one incoming tile, drawing each comparison form only once. A tile with the incoming art
    /// as it was copied is the same only when its graphs draw with the same designs here
    /// ([`Self::draws_alike`]). With Size Tile to Art on, a tile whose graphs are drawn again with this document's
    /// designs, and one that shows type or graphs, which can have another size in each document
    /// ([`crate::cmd::tile_fit::shows_measured_art`]), is found by its art when the document has fitted it to
    /// that art. One that still has another rectangle than the incoming tile, as a pasted tile does, isn't the
    /// same.
    fn pattern_matcher<'a>(
        &'a self,
        d: &'a Document,
        theirs: &'a PatternDef,
        same_doc: bool,
        out: &'a Imported,
    ) -> impl Fn(&PatternDef) -> bool + 'a {
        let incoming = Arc::new(Node::group(vectorcraft_doc::NodeId(0), theirs.art.clone()));
        let alike = OnceCell::new();
        let redrawn = [OnceCell::new(), OnceCell::new()];
        move |ours| {
            let bare = |p: &PatternDef| {
                let tile = if p.size_tile_to_art { theirs.tile } else { p.tile };
                PatternDef { name: String::new(), tile, art: vec![], ..p.clone() }
            };
            if bare(ours) != bare(theirs) || !self.same_densities(d, ours.art.iter().map(|art| &**art), theirs.art.iter().map(|art| &**art)) {
                return false;
            }
            let def = ours;
            let same_tile = def.tile == theirs.tile;
            let ours = all_as_copied(d, &out.variants, &def.art);
            let resizes = || def.size_tile_to_art && crate::cmd::tile_fit::shows_measured_art(d, def);
            if (same_tile || resizes())
                && same_art(&out.relink, &ours, &theirs.art)
                && *alike.get_or_init(|| self.draws_alike(d, &incoming, same_doc, out))
                && (same_tile || crate::cmd::graph::tile_fits_art(d, def))
            {
                return true;
            }
            let ours = Arc::new(Node::group(vectorcraft_doc::NodeId(0), ours));
            redrawn.iter().zip([false, true]).any(|(cached, as_drawn)| {
                cached
                    .get_or_init(|| self.redrawn_art(d, &incoming, same_doc, out, as_drawn))
                    .as_ref()
                    .is_some_and(|art| same_symbol_art(&out.relink, &ours, &incoming, Some(art)))
            }) && (same_tile || crate::cmd::graph::tile_fits_art(d, def))
        }
    }

    /// Symbol art `art` relinked as `out` has placed its resources, with its graphs drawn again with
    /// the designs of `d` that draw them otherwise ([`Self::design_differs`]), as a paste that adds
    /// the symbol draws it, to compare ([`same_symbol_art`]). `None` when no graph of it draws with
    /// such a design.
    fn redrawn_art(&self, d: &Document, art: &Arc<Node>, same_doc: bool, out: &Imported, as_drawn: bool) -> Option<Redrawn> {
        let names = crate::cmd::graph::drawn_designs(art);
        if names.is_empty() {
            return None;
        }
        let differs: BTreeSet<String> = d
            .graph_designs
            .iter()
            .filter(|x| names.contains(&x.name) && self.design_differs(d, x, same_doc, out, as_drawn))
            .map(|x| x.name.clone())
            .collect();
        if differs.is_empty() {
            return None;
        }
        let mut art = Arc::clone(art);
        out.relink.node(Arc::make_mut(&mut art), &mut RelinkedMasks::default());
        // Comparing art must not consume document ids.
        let mut d = d.clone();
        // The paste lays out the type of the art it adds before it draws the graphs again, as
        // [`Imported::lay_out_added`] does, and a graph's plot can be placed by its labels' boxes.
        refresh_bounds_but_inline(&mut d, |_, lay| lay(&mut art));
        crate::cmd::graph::redraw_detached(&mut d, Arc::make_mut(&mut art), &differs);
        Some(Redrawn { art: unstyled(&art), designs: differs })
    }

    /// Graph designs: the document's design of a name stays as it is and the pasted graphs draw
    /// with it ([`Imported::kept_designs`]); a design the document lacks is added under its name, its art following the
    /// resources placed above, with fresh ids. Called once every other resource is placed.
    fn import_graph_designs(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported) -> Result<()> {
        // Every name the pasted graphs draw with whose design in the document would draw them
        // otherwise: another design of that name, one the clipboard holds no design for (deleted
        // and made again), or, from another document, the same art when a resource came in renamed
        // or a swatch took the document's color, that the design's art uses. (An SVG filter effect
        // carries its definition, so a filter that draws otherwise makes the art differ.)
        for name in used.names.get(&Res::GraphDesign).into_iter().flatten() {
            if let Some(design) = d.graph_designs.iter().find(|g| g.name == *name)
                && self.design_differs(d, design, same_doc, out, true)
            {
                out.kept_designs.insert(name.clone());
                out.keeps_different_design = out.keeps_different_design || self.design_differs(d, design, same_doc, out, false);
            }
        }
        for g in self.graph_designs.iter().filter(|g| used.has(Res::GraphDesign, &g.name)) {
            if d.graph_designs.iter().any(|x| x.name == g.name) {
                out.placed(Res::GraphDesign, &g.name, &Placed::Existing);
                continue;
            }
            if d.graph_designs.len() >= GraphDesign::MAX {
                return Err(EngineError::Other(format!("a document keeps at most {} graph designs", GraphDesign::MAX)));
            }
            let mut art = (*g.art).clone();
            out.relink.node(&mut art, &mut RelinkedMasks::default());
            let own = d.reid_with_connectors(&art);
            d.carry_set_densities(&art, &own, &self.stored_set_densities);
            d.graph_designs.push(GraphDesign { name: g.name.clone(), art: Arc::new(own) });
            out.placed(Res::GraphDesign, &g.name, &Placed::Added);
            out.added_designs.insert(g.name.clone());
            if self.rewrapped_designs.contains(&g.name) {
                out.kept_designs.insert(g.name.clone());
            }
        }
        Ok(())
    }
}

/// The graphic styles of the document a paste goes into, by name and by id, so that each pasted
/// style is looked up rather than searched for among all of them.
#[derive(Debug, Default)]
struct StyleIndex {
    names: NameList,
    /// The first style of each id but 0, which stands for none.
    ids: HashMap<u32, usize>,
    /// The highest id.
    top_id: u32,
}

impl StyleIndex {
    fn of(styles: &[GraphicStyle]) -> Self {
        let mut index = Self::default();
        for g in styles {
            index.push(&g.name, g.id);
        }
        index
    }

    /// Note the style added after the others, named `name` with id `id`.
    fn push(&mut self, name: &str, id: u32) {
        self.number(self.names.len, id);
        self.names.push(name);
    }

    /// Note that style `i` has id `id`.
    fn number(&mut self, i: usize, id: u32) {
        if id != 0 {
            self.ids.entry(id).or_insert(i);
            self.top_id = self.top_id.max(id);
        }
    }

    /// An id no style of `d`, the document of this index, has ([`Document::next_graphic_style_id`]).
    fn next_id(&self, d: &Document) -> u32 {
        self.top_id.checked_add(1).unwrap_or_else(|| d.next_graphic_style_id())
    }
}

/// Where a loaded text style is in the document ([`import_text_styles`]).
pub(crate) struct LoadedStyle {
    /// A paragraph style (else a character style).
    pub para: bool,
    /// Its name in the document.
    pub name: String,
    /// It was added (else the document's own was the same).
    pub added: bool,
}

/// Add every character style of `src` (with `chars`) and every paragraph style (with `paras`) to
/// `d`, with the swatches, patterns and what their art uses (styles of the other kind included)
/// that the styles' fill and stroke lead to, as Paste adds those of pasted type
/// ([`Clipboard::import_into`]; a global or spot color whose name `d` gives another color is
/// `d`'s). Each style, symbol and pattern is placed after those it uses, so that a style follows
/// a pattern added under a free name and a pattern follows a style renamed on the way in. A style
/// `d` has under its name, or a numbered copy of it ("Body 2"), that is the same once relinked is
/// used; any other is added under a free name. → each style of `src` placed, in order, character
/// styles first, and the warnings of the import. An error, as [`Clipboard::import_into`] gives.
pub(crate) fn import_text_styles(src: &Document, d: &mut Document, chars: bool, paras: bool) -> Result<(Vec<LoadedStyle>, Vec<String>)> {
    let library = OnceCell::new();
    let defs = Defs::of(src, &library);
    let used = Used::of_text_styles(&defs, chars, paras);
    let clip = Clipboard::with_used(src, &used, &defs, vec![]);
    let before = [&d.char_styles, &d.para_styles].map(|l| l.iter().map(|s| s.name.clone()).collect::<BTreeSet<_>>());
    let mut out = clip.import_used(d, &used, &SwatchChoices::default(), false)?;
    let mut placed: Vec<LoadedStyle> = vec![];
    let mut seen: HashSet<(bool, String)> = HashSet::new();
    let mut loaded: HashSet<(bool, &str)> = HashSet::new();
    for (para, r, list) in [(false, Res::CharStyle, &clip.char_styles), (true, Res::ParaStyle, &clip.para_styles)] {
        for s in list {
            let first = loaded.insert((para, s.name.as_str()));
            let repeat = if first { None } else { out.repeated.get_mut(&(r, s.name.clone())).and_then(VecDeque::pop_front) };
            let name = repeat.unwrap_or_else(|| out.relink.renamed(r, &s.name));
            let again = !seen.insert((para, name.clone()));
            let added = !again && !before[usize::from(para)].contains(&name);
            placed.push(LoadedStyle { para, name, added });
        }
    }
    Ok((placed, out.warnings))
}

/// Add to `d` the swatches, patterns, symbols and brushes (and what their art uses) that the
/// appearance `look` of `src` and the character style attributes `attrs` of `src` paint with, as
/// [`import_text_styles`] adds those of loaded styles, and give back `look` and `attrs` relinked to
/// them (a resource `d` has under the same name and with the same contents is used; another is
/// added under a free name; a global or spot color whose name `d` gives another color is `d`'s;
/// an SVG filter whose name `d` gives another filter is renamed).
pub(crate) fn import_looks(
    src: &Document,
    d: &mut Document,
    look: &Appearance,
    attrs: &Map<String, Value>,
) -> Result<(Appearance, Map<String, Value>, Vec<String>)> {
    import_looks_with(src, d, look, attrs, &SwatchChoices::default())
}

/// [`import_looks`], with `choices` for a global or spot color whose name `d` gives another color.
fn import_looks_with(
    src: &Document,
    d: &mut Document,
    look: &Appearance,
    attrs: &Map<String, Value>,
    choices: &SwatchChoices,
) -> Result<(Appearance, Map<String, Value>, Vec<String>)> {
    let library = OnceCell::new();
    let defs = Defs::of(src, &library);
    let mut used = Used::default();
    used.follow(&defs, vec![Source::Appearance(look), Source::Attrs(attrs)]);
    // The look goes on an empty path, so that its SVG filters are renamed where `d` gives their
    // names other filters, as a pasted object's are.
    let carrier = Node::path(vectorcraft_doc::NodeId(0), craft_geom::PathData::default(), look.clone());
    let clip = Clipboard::with_used(src, &used, &defs, vec![carrier]);
    let out = clip.import_used(d, &used, choices, false)?;
    let (mut look, mut attrs) = (look.clone(), attrs.clone());
    out.relink.appearance(&mut look);
    out.relink.attrs(&mut attrs);
    Ok((look, attrs, out.warnings))
}

/// The character attributes of `attrs` that paint with a pattern, without its font and other paints.
fn pattern_paints(attrs: &Map<String, Value>) -> Map<String, Value> {
    let painted = |(k, _): &(&String, &Value)| crate::cmd::textstyles::attr_pattern(attrs, k).is_some();
    attrs.iter().filter(painted).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Add to `d` the patterns that the character attributes `attrs` paint with, from `src`
/// ([`pattern_resources`]), and relink `attrs` to them. A global or spot color of their art keeps
/// its color, under a number where `d` gives its name another one.
pub(crate) fn import_patterns(src: &Document, d: &mut Document, attrs: &mut Map<String, Value>) -> Result<Vec<String>> {
    let (_, paints, warnings) = import_looks_with(src, d, &Appearance::default(), &pattern_paints(attrs), &SwatchChoices::add_all())?;
    attrs.extend(paints);
    Ok(warnings)
}

/// A document holding the patterns that the character attributes `attrs` of `src` paint with and
/// the resources their art uses, for [`import_patterns`] to add to another document. `None` when
/// they paint with no pattern of `src`. An error when the document would copy the opacity masks shared
/// in that art into too many objects ([`Clipboard::check_document_masks`]).
pub(crate) fn pattern_resources(src: &Document, attrs: &Map<String, Value>) -> Result<Option<Document>> {
    let paints = pattern_paints(attrs);
    let library = OnceCell::new();
    let defs = Defs::of(src, &library);
    let mut used = Used::default();
    used.follow(&defs, vec![Source::Attrs(&paints)]);
    let clip = Clipboard::with_used(src, &used, &defs, vec![]);
    if clip.patterns.is_empty() {
        return Ok(None);
    }
    clip.check_document_masks()?;
    Ok(Some(clip.to_document()))
}

/// The resources graph designs `names` of `src` use, through the definitions they lead to.
fn designs_used(defs: &Defs<'_>, names: &[String]) -> Used {
    let mut used = Used::default();
    let mut todo = vec![];
    for n in names {
        used.note(defs, Ref::Name(Res::GraphDesign, n), &mut todo);
    }
    used.follow(defs, todo);
    used
}

/// A document holding `src`'s graph designs and the swatches, patterns, symbols, styles, brushes
/// and images their art uses, and nothing else: what a document opened as a library keeps for the
/// Graph Column and Graph Marker dialogs. `None` when `src` has no graph designs. An error when the
/// document would copy the opacity masks shared in that art into too many objects
/// ([`Clipboard::check_document_masks`]).
pub(crate) fn graph_design_library(src: &Document) -> Result<Option<Document>> {
    if src.graph_designs.is_empty() {
        return Ok(None);
    }
    let names: Vec<String> = src.graph_designs.iter().map(|g| g.name.clone()).collect();
    let library = OnceCell::new();
    let defs = Defs::of(src, &library);
    let used = designs_used(&defs, &names);
    let clip = Clipboard::with_used(src, &used, &defs, vec![]);
    clip.check_document_masks()?;
    let mut d = clip.to_document();
    // A new document's default swatches and graphic styles give way to the source's of the same
    // name or id, so a design draws with the source's.
    let defaults = d.swatches.len().saturating_sub(clip.swatches.len());
    let mut i = 0;
    d.swatches.retain(|s| {
        i += 1;
        i > defaults || !clip.swatches.iter().any(|c| c.name == s.name)
    });
    // The swatch groups are all a new document's.
    for g in d.swatch_groups.iter_mut() {
        g.swatches.retain(|s| !clip.swatches.iter().any(|c| c.name == s.name));
    }
    let defaults = d.graphic_styles.len().saturating_sub(clip.graphic_styles.len());
    let mut i = 0;
    d.graphic_styles.retain(|g| {
        i += 1;
        i > defaults || !clip.graphic_styles.iter().any(|c| (c.id != 0 && c.id == g.id) || c.name == g.name)
    });
    // The symbols keep their Symbol Options, which the document keeps by name.
    for (name, options) in &clip.symbol_options {
        options.give(&mut d, name);
    }
    d.title = src.title.clone();
    Ok(Some(d))
}

/// Add graph designs `names` of `src` to `d`, with the swatches, patterns, symbols, styles,
/// brushes and images their art uses, placed as Paste places them ([`Clipboard::import_into`]; a
/// global or spot color whose name `d` gives another color is `d`'s). A design `d` has under the
/// same name stays as it is, and the art of `src`'s design of that name is not followed. → the
/// names of the designs added ([`Imported::added_designs`]): those of `names` `d` lacked, and those
/// their art uses; with the symbols added and the designs `d` kept that their art draws with
/// ([`Imported::added_symbols`], [`Imported::kept_designs`]). An error, with `d` unchanged, when `d`
/// would hold more than [`GraphDesign::MAX`] designs.
pub(crate) fn import_graph_designs(src: &Document, d: &mut Document, names: &[String]) -> Result<Imported> {
    let library = OnceCell::new();
    let held = |n: &str| d.graph_designs.iter().any(|x| x.name == n);
    let followed: Vec<GraphDesign> = src.graph_designs.iter().filter(|g| names.contains(&g.name) || !held(&g.name)).cloned().collect();
    let used = designs_used(&Defs { graph_designs: &followed, ..Defs::of(src, &library) }, names);
    let clip = Clipboard::with_used(src, &used, &Defs::of(src, &library), vec![]);
    clip.import_used(d, &used, &SwatchChoices::default(), false)
}

/// Whether `name` ends in a space and a number, as a numbered copy's name ("Ink 2") does.
pub(crate) fn numbered_name(name: &str) -> bool {
    name.rsplit_once(' ').is_some_and(|(_, k)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
}

/// Incoming plate and swatch names stay available to their original owners.
struct SwatchNames<'a> {
    plates: BTreeSet<String>,
    occupied: BTreeSet<String>,
    orphaned: BTreeSet<String>,
    /// [`SwatchChoices::reserved`].
    reserved: &'a BTreeMap<String, Swatch>,
    /// The RGB colors that the tints of the pasted spot swatches are mixed from, by the swatches' names
    /// ([`Clipboard::tint_source_of`]).
    tints: BTreeMap<String, Color>,
}

/// Where a swatch is in a document: the color group it is in, counted from 1 (0: none), and its place
/// there. Places sort in the order [`Document::swatches_iter`] gives the swatches.
pub(in crate::cmd) type SwatchPlace = (usize, usize);

/// The swatches of the document a paste goes into by name, kept as the paste adds to them, so that each
/// pasted swatch is looked up rather than searched for among all of them.
#[derive(Debug, Default)]
pub(in crate::cmd) struct SwatchIndex {
    /// The first swatch of each name.
    at: HashMap<String, SwatchPlace>,
    /// Those of them named as a numbered copy ("Ink 2") of a name, by the name they are numbered after.
    copies: HashMap<String, BTreeSet<SwatchPlace>>,
    /// The names of the color groups.
    groups: HashSet<String>,
}

impl SwatchIndex {
    pub(in crate::cmd) fn of(d: &Document) -> Self {
        let mut index = Self::default();
        for (i, w) in d.swatches.iter().enumerate() {
            index.note(&w.name, (0, i));
        }
        for (g, group) in d.swatch_groups.iter().enumerate() {
            index.groups.insert(group.name.clone());
            for (i, w) in group.swatches.iter().enumerate() {
                index.note(&w.name, (g + 1, i));
            }
        }
        index
    }

    /// Note the color group named `name` added after the others.
    pub(in crate::cmd) fn note_group(&mut self, name: &str) {
        self.groups.insert(name.to_string());
    }

    /// Note the swatch at `place`, named `name`, after those before it.
    pub(in crate::cmd) fn note(&mut self, name: &str, place: SwatchPlace) {
        #[cfg(test)]
        counts::read_name();
        // Only the first swatch of a name is found by it.
        if self.at.contains_key(name) {
            return;
        }
        self.at.insert(name.to_string(), place);
        if numbered_name(name)
            && let Some((base, _)) = name.rsplit_once(' ')
        {
            self.copies.entry(base.to_string()).or_default().insert(place);
        }
    }

    /// Drop swatch `name` when it is an ungrouped one → its place among those. The places of the others
    /// stay as they are. Another swatch of that name, which no swatch an import adds has, is not found
    /// after it.
    pub(in crate::cmd) fn forget_ungrouped(&mut self, name: &str) -> Option<usize> {
        let place = self.at.get(name).copied().filter(|(group, _)| *group == 0)?;
        self.at.remove(name);
        if let Some((base, _)) = name.rsplit_once(' ')
            && let Some(copies) = self.copies.get_mut(base)
        {
            copies.remove(&place);
        }
        Some(place.1)
    }

    /// Note that the ungrouped swatch at `from`, named `name`, is at `to` now, closer to the first one. Several swatches
    /// that move up are noted in their order: the one that was at `to` has left the index or moved up before.
    pub(in crate::cmd) fn moved(&mut self, name: &str, from: usize, to: usize) {
        let (from, to) = ((0, from), (0, to));
        // A later swatch of a name is not in the index.
        let Some(place) = self.at.get_mut(name).filter(|place| **place == from) else { return };
        *place = to;
        if let Some((base, _)) = name.rsplit_once(' ')
            && let Some(copies) = self.copies.get_mut(base)
            && copies.remove(&from)
        {
            copies.insert(to);
        }
    }

    /// The swatch of `d` at `place`.
    fn swatch_at(d: &Document, (group, i): SwatchPlace) -> Option<&Swatch> {
        match group.checked_sub(1) {
            Some(g) => d.swatch_groups.get(g)?.swatches.get(i),
            None => d.swatches.get(i),
        }
    }

    /// Swatch `name` of `d`, the document of this index, as [`Document::swatch`] finds it.
    pub(in crate::cmd) fn get<'d>(&self, d: &'d Document, name: &str) -> Option<&'d Swatch> {
        let found = self.at.get(name).and_then(|&place| Self::swatch_at(d, place));
        found.or_else(|| (name == REGISTRATION).then(registration))
    }

    /// [`Document::swatch_name_taken`].
    fn taken(&self, name: &str) -> bool {
        name == REGISTRATION || self.at.contains_key(name) || self.groups.contains(name)
    }

    /// The names of the swatches of `d` that may be `base` or a numbered copy of it, in the document's
    /// order. `plate`: copies with a shortened name count ([`numbered_swatch_name`]).
    fn near<'d>(&self, d: &'d Document, base: &str, plate: bool) -> Vec<&'d str> {
        let mut places: BTreeSet<SwatchPlace> = self.at.get(base).into_iter().chain(self.copies.get(base).into_iter().flatten()).copied().collect();
        if plate {
            for head in plate_copy_heads(base) {
                places.extend(self.copies.get(&head).into_iter().flatten());
            }
        }
        places.into_iter().filter_map(|place| Self::swatch_at(d, place)).map(|w| w.name.as_str()).collect()
    }
}

/// What stands before the number in each name [`numbered_swatch_name`] gives a raster plate's copies
/// of `base`. It depends on the number's length only.
fn plate_copy_heads(base: &str) -> BTreeSet<String> {
    let numbers = (0..).map_while(|digits| 10usize.checked_pow(digits));
    numbers.filter_map(|i| Some(numbered_swatch_name(base, i, true).rsplit_once(' ')?.0.to_string())).collect()
}

/// A plate copy with ambiguous provenance must carry the full source name's tag.
fn swatch_copy(base: &str, name: &str, plate: bool) -> bool {
    let tagged = name.rsplit_once(' ').is_some_and(|(head, _)| has_swatch_source_tag(head));
    if plate && name != base && (tagged || could_be_legacy_plate_prefix(base)) { numbered_swatch_copy(base, name) } else { copy_of(base, name) }
}

/// Swatch `w` in `d` ([`existing_matching`]), else added under a free name (swatches and colour groups
/// share one namespace) → where it went, and whether `reserved` ([`SwatchNames::reserved`]) changed its
/// name. `index`: the swatches of `d`, which the one added joins. `source` is the
/// pasted swatch `w` stands for, before its links were relinked. A numbered name skips the names
/// in `reserved`. A numbered name in `reserved` ("Ink 2") that `d` does not use is kept for the
/// swatch it is reserved for: that swatch comes in under it, not as a numbered copy of it that `d`
/// has, and another swatch of that name gets a number. A numbered copy in `d` whose name is
/// reserved for another swatch, and that is that swatch with its links as `relink` gives them, is
/// left to it, whether or not the import brings that swatch.
fn add_swatch(
    d: &mut Document,
    index: &mut SwatchIndex,
    w: &Swatch,
    source: &Swatch,
    same_doc: bool,
    relink: &Relink,
    namespace: &SwatchNames<'_>,
) -> (Placed, bool) {
    let reserved = namespace.reserved;
    let plate = namespace.plates.contains(&w.name);
    let copy = |n: &str| swatch_copy(&w.name, n, plate);
    let permitted = |n: &str| n == w.name || (!namespace.occupied.contains(n) && (!plate || n.len() <= vectorcraft_doc::separated::MAX_NAME));
    let tints = namespace.tints.get(&source.name).copied();
    let same = |n: &str| {
        index.get(d, n).is_some_and(|t| *t == Swatch { name: n.to_string(), ..w.clone() } && (!is_base(source) || tints_alike(d, t, tints)))
    };
    let kept = (!same_doc && numbered_name(&w.name) && !index.taken(&w.name)).then(|| reserved.get(&w.name)).flatten();
    let (owns, held) = (kept.is_some_and(|o| o == source), kept.is_some_and(|o| o != source));
    let is_owner = |t: &Swatch, o: &Swatch| {
        let mut o = o.clone();
        relink.paint(&mut o.paint);
        *t == o
    };
    let theirs = |n: &str| n != w.name && copy(n) && reserved.get(n).is_some_and(|o| o != source && index.get(d, n).is_some_and(|t| is_owner(t, o)));
    let near = index.near(d, &w.name, plate);
    let names = || near.iter().copied();
    let excluded = Cell::new(false);
    let found = existing_matching(
        &w.name,
        names().filter(|n| {
            let t = theirs(n);
            excluded.set(excluded.get() || t);
            !t && (!plate || permitted(n))
        }),
        same_doc,
        same,
        copy,
    );
    let reused = |p: &Option<Placed>| match p {
        Some(Placed::Reused(n)) => Some(n.clone()),
        _ => None,
    };
    let passed_over = excluded.get() && reused(&found) != reused(&existing_matching(&w.name, names(), same_doc, same, copy));
    let over_copy = match found {
        Some(p) if !owns => return (p, passed_over),
        found => found.is_some(),
    };
    let mut skipped = held;
    let name = if index.taken(&w.name) || held || (plate && namespace.orphaned.contains(&w.name)) {
        let mut free = |n: &String| {
            let taken = index.taken(n);
            skipped |= !taken && reserved.contains_key(n);
            !taken && !reserved.contains_key(n) && permitted(n)
        };
        (2..).map(|i| numbered_swatch_name(&w.name, i, plate)).find(&mut free).unwrap_or_else(|| d.free_swatch_name(&w.name))
    } else {
        w.name.clone()
    };
    index.note(&name, (0, d.swatches.len()));
    d.swatches.push(Swatch { name: name.clone(), ..w.clone() });
    (Placed::added(&w.name, name), over_copy || skipped || passed_over)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::remeasure_tree;
    use vectorcraft_doc::comparable_art;

    /// The warnings of an import follow the reply's own, joined and one by one. A reply without `warningDetails` keeps
    /// its `warning` as the first of them, and an import without warnings leaves the reply as it is.
    #[test]
    fn import_warnings_follow_the_replys_own() {
        let import = ["b".to_string(), "c".to_string()];
        for (reply, warning, details) in [
            (json!({"added": 1}), "b; c", json!(["b", "c"])),
            (json!({"warning": "a; d"}), "a; d; b; c", json!(["a; d", "b", "c"])),
            (json!({"warning": "a; d", "warningDetails": ["a", "d"]}), "a; d; b; c", json!(["a", "d", "b", "c"])),
        ] {
            let mut out = reply.clone();
            Imported::warn(&[], &mut out);
            assert_eq!(out, reply);
            Imported::warn(&import, &mut out);
            assert_eq!((&out["warning"], &out["warningDetails"]), (&json!(warning), &details), "{reply}");
        }
    }

    /// Pasted art takes the names its swatches and patterns have in the document in each paint it keeps
    /// beside its appearance.
    #[test]
    fn paints_kept_beside_the_appearance_are_relinked() {
        use vectorcraft_doc::shaper::{EdgeEdit, ShaperSpec};
        use vectorcraft_doc::{NodeId, SymbolOverride};

        let linked = |name: &str| Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 };
        let painted = |swatch: &str, pattern: &str| {
            let mut n = Node::group(NodeId(1), vec![]);
            let paints = (Some(vectorcraft_doc::pattern::pattern_paint(pattern)), Some(linked(swatch)));
            let mut extras = n.extras_mut();
            extras.colorize = Some(Box::new(linked(swatch)));
            extras.repeater_color = Some(Box::new(linked(swatch)));
            extras.symbol_overrides = vec![SymbolOverride { fill: paints.0, stroke: paints.1, ..Default::default() }];
            // A look that a Shaper group gives an edge, with a Duotone.
            let mut look = Appearance::basic(Paint::None, linked(swatch), 1.0);
            look.effects.push(Effect { id: DUOTONE.into(), params: json!({"tones": [{"swatch": swatch}]}), visible: true });
            let edge = EdgeEdit { source: 0, sides: [vec![], vec![]], anchor: craft_geom::Point::ZERO, erase: false, paint: Some(look) };
            extras.shaper = Some(Box::new(ShaperSpec { faces: vec![], edges: vec![edge] }));
            drop(extras);
            n
        };
        let renamed = |from: &str, to: &str| BTreeMap::from([(from.to_string(), to.to_string())]);
        let renames = BTreeMap::from([(Res::Swatch, renamed("Ink", "Ink 2")), (Res::Pattern, renamed("Checks", "Checks 2"))]);
        let mut art = painted("Ink", "Checks");
        Relink { renames, ..Relink::default() }.links(&mut art, &mut ChangedMasks::default());
        assert_eq!(art, painted("Ink 2", "Checks 2"));
    }

    /// The outline that area type flows around doesn't tell definitions apart when a wrap object in the
    /// art gives both the same one now. Its options do, and so does an outline without a wrap object in
    /// the art.
    #[test]
    fn a_definition_is_the_same_with_other_wrap_outlines() {
        use vectorcraft_doc::text::WrapShape;
        use vectorcraft_doc::{NodeId, TextKind, TextObject, TextWrap};

        let rect = |w: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, w, 10.0));
        let art = |id: u64, width: f64, offset: f64, with_object: bool| {
            let mut text = TextObject::point(craft_geom::Point::ZERO, "word", Default::default());
            text.kind = TextKind::Area { frame: rect(100.0) };
            text.wrap = vec![WrapShape { path: rect(width), member_ends: vec![], wrap: TextWrap { offset, invert: false } }];
            let text = NodeKind::Text(Box::new(text));
            let mut children = vec![Arc::new(Node::new(NodeId(id + 1), text))];
            if with_object {
                let label = TextObject::point(craft_geom::Point::ZERO, "Label", Default::default());
                let mut object = Node::new(NodeId(id + 2), NodeKind::Text(Box::new(label)));
                object.extras_mut().wrap = Some(TextWrap::default());
                children.push(Arc::new(object));
            }
            [Arc::new(Node::group(NodeId(id), children))]
        };
        assert!(same_definition(&art(1, 20.0, 6.0, true), &art(10, 30.0, 6.0, true)));
        assert!(!same_definition(&art(1, 20.0, 6.0, true), &art(10, 20.0, 9.0, true)), "other options");
        assert!(same_definition(&art(1, 20.0, 6.0, false), &art(10, 20.0, 6.0, false)));
        assert!(!same_definition(&art(1, 20.0, 6.0, false), &art(10, 30.0, 6.0, false)), "no wrap object to make them from");
        // A document's own art is measured already, and can still have the shapes it was stored with.
        let mut measured = art(1, 20.0, 6.0, true);
        assert!(remeasure_tree(&mut measured[0]));
        assert!(same_definition(&measured, &art(10, 30.0, 6.0, true)));
        assert!(!same_definition(&measured, &art(10, 30.0, 9.0, true)), "other options");
        // In a document the inline graphics have the sizes of their symbols, which a library's lack.
        let showing = |id: u64, width: f64, bounds: Option<craft_geom::Rect>| {
            let mut art = art(id, width, 6.0, true);
            let object = &mut Arc::make_mut(&mut art[0]).children_mut().unwrap()[1];
            let NodeKind::Text(label) = &mut Arc::make_mut(object).kind else { panic!("expected type") };
            let mut mark = vectorcraft_doc::InlineArt::new("Mark");
            mark.bounds = bounds;
            label.runs.push(vectorcraft_doc::TextRun::inline(mark, Default::default()));
            art
        };
        let sized = showing(1, 20.0, Some(craft_geom::Rect::new(0.0, 0.0, 60.0, 10.0)));
        assert!(same_definition(&sized, &showing(10, 30.0, None)));
        let sizes = HashMap::from([("Mark".into(), craft_geom::Rect::new(0.0, 0.0, 60.0, 10.0))]);
        let resolved = wrapped_now(&sized, &sizes);
        let children = resolved[0].children().unwrap();
        let NodeKind::Text(label) = &children[1].kind else { panic!("expected type") };
        assert_eq!(label.runs.last().unwrap().inline.as_ref().unwrap().bounds, sizes.get("Mark").copied());
        let NodeKind::Text(area) = &children[0].kind else { panic!("expected type") };
        assert!(area.wrap[0].path.bounds().unwrap().width() >= 60.0, "the wrap includes the inline graphic");
        // Art that differs in more than what a layout sets is compared once, before its type is laid out.
        let laid_out = std::cell::RefCell::new(vec![]);
        let same = |a: &[Arc<Node>], b: &[Arc<Node>]| {
            let measured = |n: &Arc<Node>| crate::session::has_text_where(n, &mut |t| t.cached_bounds.is_some());
            laid_out.borrow_mut().push(a.iter().chain(b).any(measured));
            same_but_ids(a, b)
        };
        assert!(!same_wrapped_now(&art(1, 20.0, 6.0, true), &art(10, 30.0, 9.0, true), same));
        assert_eq!(laid_out.take(), [false]);
    }

    /// Art whose objects share an opacity mask of wrapped type goes on sharing it, both with the wrap taken
    /// out for the first comparison and wrapped again for the second.
    #[test]
    fn wrapped_definitions_are_compared_with_their_opacity_masks_shared() {
        use vectorcraft_doc::text::WrapShape;
        use vectorcraft_doc::{NodeId, OpacityMask, TextKind, TextWrap};

        let rect = |w: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, w, 10.0));
        let art = |id: u64, width: f64| -> Vec<Arc<Node>> {
            let mut text = TextObject::point(craft_geom::Point::ZERO, "word", Default::default());
            text.kind = TextKind::Area { frame: rect(100.0) };
            text.wrap = vec![WrapShape { path: rect(width), member_ends: vec![], wrap: TextWrap::default() }];
            let label = TextObject::point(craft_geom::Point::ZERO, "Label", Default::default());
            let mut object = Node::new(NodeId(id + 1), NodeKind::Text(Box::new(label)));
            object.extras_mut().wrap = Some(TextWrap::default());
            let members = vec![Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(text)))), Arc::new(object)];
            let mask = OpacityMask::new(Node::group(NodeId(id + 2), members), true);
            (id + 3..id + 6).map(|id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))))).collect()
        };
        let shared = std::cell::RefCell::new(vec![]);
        let same = |a: &[Arc<Node>], b: &[Arc<Node>]| {
            for art in [a, b] {
                let masks: Vec<_> = art.iter().filter_map(|n| n.extras().mask.as_deref()).collect();
                shared.borrow_mut().push(masks.iter().filter(|m| Arc::ptr_eq(&m.art, &masks[0].art)).count());
            }
            same_but_ids(a, b)
        };
        assert!(same_wrapped_now(&art(1, 20.0), &art(10, 30.0), same));
        assert_eq!(shared.take(), [3; 4]);
    }

    /// How many of `objects` have the opacity mask art that the first one has.
    fn sharing_the_first_mask(objects: &[Arc<Node>]) -> usize {
        let art = |n: &Arc<Node>| n.extras().mask.as_deref().map(|m| Arc::clone(&m.art)).unwrap();
        let first = art(&objects[0]);
        objects.iter().filter(|n| Arc::ptr_eq(&art(n), &first)).count()
    }

    /// Relinking objects that share an opacity mask makes one copy of it, and art compared with relinked art
    /// matches by the names in the mask.
    #[test]
    fn relinked_objects_go_on_sharing_an_opacity_mask() {
        use vectorcraft_doc::{NodeId, OpacityMask};

        let art = |id: u64, swatch: &str| -> Vec<Arc<Node>> {
            let ink = Paint::Solid { color: Color::BLACK, swatch: Some(swatch.into()), tint: 1.0 };
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mask = OpacityMask::new(Node::path(NodeId(id), path, Appearance::basic(ink, Paint::None, 0.0)), true);
            (id + 1..id + 4).map(|id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))))).collect()
        };
        let renames = BTreeMap::from([(Res::Swatch, BTreeMap::from([("Ink".to_string(), "Ink 2".to_string())]))]);
        let relink = Relink { renames, ..Relink::default() };
        let mut masks = RelinkedMasks::default();
        let mut relinked = art(1, "Ink");
        relinked.iter_mut().for_each(|n| relink.node(Arc::make_mut(n), &mut masks));
        assert_eq!(relinked, art(1, "Ink 2"));
        assert_eq!(sharing_the_first_mask(&relinked), 3);

        let theirs = art(1, "Ink");
        assert_eq!([art(20, "Ink 2"), art(20, "Ink")].map(|ours| same_art(&relink, &ours, &theirs)), [true, false]);
    }

    /// Two added graph designs whose objects share an opacity mask of type go on sharing it once the type is
    /// laid out.
    #[test]
    fn added_graph_designs_are_laid_out_with_their_opacity_mask_shared() {
        use vectorcraft_doc::{NodeId, OpacityMask};

        let label = TextObject::point(craft_geom::Point::ZERO, "Label", Default::default());
        let mask = OpacityMask::new(Node::new(NodeId(1), NodeKind::Text(Box::new(label))), true);
        let design = |id: u64, name: &str| {
            let art = Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())));
            GraphDesign { name: name.into(), art: Arc::new(art) }
        };
        let mut d = Document::new(100.0, 100.0);
        d.graph_designs.extend([design(2, "Bar"), design(3, "Dot")]);
        let mut imported = Imported { added_designs: ["Bar".to_string(), "Dot".to_string()].into(), ..Imported::default() };
        imported.lay_out_added(&mut d, &mut AddedWrap::new());
        let arts: Vec<Arc<Node>> = d.graph_designs.iter().map(|g| Arc::clone(&g.art)).collect();
        assert_eq!(sharing_the_first_mask(&arts), 2);
        let NodeKind::Text(label) = &arts[0].extras().mask.as_deref().unwrap().art.kind else { panic!("expected type") };
        assert!(label.cached_bounds.is_some_and(|bounds| bounds.width() > 0.0));
    }

    /// Brushes whose art differs in its ids only are the same; another shape is not.
    #[test]
    fn brushes_are_compared_whatever_ids_their_art_has() {
        use vectorcraft_doc::{Appearance, NodeId};

        let brush = |id: u64, width: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, width, 10.0));
            let art = Node::group(NodeId(id), vec![Arc::new(Node::path(NodeId(id + 1), path, Appearance::default_art()))]);
            Brush { name: "Ink".into(), kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() }) }
        };
        let r = Relink::default();
        assert!(same_brush(&r, &brush(3, 10.0), &brush(8, 10.0)));
        assert!(!same_brush(&r, &brush(3, 10.0), &brush(8, 20.0)));
    }

    /// Stored art whose ids give a random Transform effect other values is not the same, and a copy that holds
    /// the values is. The id of the path in an Objects on Path group in a blend does not count, nor do the ids of a
    /// graph's objects when the graph is drawn again.
    #[test]
    fn stored_art_is_compared_with_its_random_values() {
        use vectorcraft_doc::{Appearance, NodeId, random_transform::settle_own};

        let square = |id: u64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(id), path, Appearance::default_art());
            let params = json!({"moveH": 30, "random": true});
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            n
        };
        let mut copy = square(3);
        settle_own(&mut copy);
        copy.id = NodeId(8);
        let r = Relink::default();
        let brush = |art: &Node| {
            let art = vectorcraft_brush::ArtBrush { art: art.clone(), ..Default::default() };
            Brush { name: "Ink".into(), kind: vectorcraft_brush::BrushKind::Art(art) }
        };
        for (theirs, same) in [(square(3), true), (copy, true), (square(8), false)] {
            assert_eq!(same_brush(&r, &brush(&square(3)), &brush(&theirs)), same);
            assert_eq!(same_definition(&[Arc::new(square(3))], &[Arc::new(theirs)]), same);
        }
        assert!(same_design(&[Arc::new(square(3))], &[Arc::new(square(8))]), "a graph draws the design with other ids");

        // A blend whose first key is an Objects on Path group of a path and an object that moves at random.
        let on_path = |[path, member]: [u64; 2]| {
            use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};
            let member = square(member);
            let record = ObjectsOnPath::new(NodeId(path), &[&member], CENTER, 0.0);
            let line = craft_geom::shapes::line(craft_geom::Point::ORIGIN, craft_geom::Point::new(50.0, 0.0));
            let mut key = Node::group(NodeId(21), vec![Arc::new(Node::path(NodeId(path), line, Appearance::default_art())), Arc::new(member)]);
            key.extras_mut().objects_on_path = Some(Box::new(record));
            Node::new(NodeId(20), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(square(22))], spec: Box::default() })
        };
        let ours = on_path([4, 3]);
        for (ids, same) in [([4, 3], true), ([8, 3], true), ([4, 8], false)] {
            let theirs = on_path(ids);
            assert_eq!(same_brush(&r, &brush(&ours), &brush(&theirs)), same, "{ids:?}");
            assert_eq!(same_definition(&[Arc::new(ours.clone())], &[Arc::new(theirs)]), same, "{ids:?}");
        }

        // A graph drawn with a design that is drawn again, one that stays, and an object beside them.
        let art = |[again, stays, beside]: [u64; 3]| {
            let graph = |id: u64, design: &str, mark: u64| {
                let mut graph = Node::group(NodeId(id), vec![Arc::new(square(mark))]);
                let markers = vec![Some(design.to_string())];
                let kind = vectorcraft_doc::GraphKind::Scatter;
                graph.extras_mut().graph = Some(Box::new(GraphSpec { kind, mark_points: true, series_markers: markers, ..Default::default() }));
                Arc::new(graph)
            };
            Arc::new(Node::group(NodeId(2), vec![graph(11, "Bar", again), graph(12, "Dot", stays), Arc::new(square(beside))]))
        };
        let ours = art([3, 4, 5]);
        for (ids, [redrawn, same]) in
            [([3, 4, 5], [true, true]), ([8, 4, 5], [true, false]), ([3, 8, 5], [false, false]), ([3, 4, 8], [false, false])]
        {
            let theirs = art(ids);
            let again = Redrawn { art: theirs.clone(), designs: ["Bar".to_string()].into() };
            assert_eq!(same_symbol_art(&r, &ours, &theirs, Some(&again)), redrawn, "{ids:?}");
            assert_eq!(same_symbol_art(&r, &ours, &theirs, None), same, "{ids:?}");
        }
    }

    /// A name is found first, then its numbered copies in the list's order, each once; the names of
    /// other resources are not candidates.
    #[test]
    fn a_name_list_finds_a_name_and_its_numbered_copies() {
        let mut names = NameList::of(["Glow 3", "Glow", "Glow 2", "Glow", "Glow 3", "Glowing", "Glow x", "Glow 2 2"]);
        assert_eq!(names.candidates("Glow").collect::<Vec<_>>(), [1, 0, 2]);
        assert_eq!(names.candidates("Glow 2").collect::<Vec<_>>(), [2, 7]);
        assert_eq!(names.candidates("None").count(), 0);
        assert_eq!(names.all("Glow"), [1, 3]);
        // In its own document the name is enough; elsewhere what it names is compared.
        assert_eq!(names.find("Glow", true, |_| false), Some(1));
        assert_eq!(names.find("Glow", false, |i| i == 2), Some(2));
        assert_eq!(names.find("Glow", false, |_| false), None);
        assert_eq!(names.find("None", true, |_| true), None);
        // The next free number, those a caller holds back skipped.
        assert_eq!(names.free_name("None", |_| false), "None");
        assert_eq!(names.free_name("None", |n| n == "None"), "None 2");
        assert_eq!(names.free_name("Glow", |n| n == "Glow 4"), "Glow 5");
        names.push("Glow 5");
        assert_eq!(names.free_name("Glow", |n| n == "Glow 4"), "Glow 6");
        assert_eq!(names.first("Glow 5"), Some(8));
    }

    /// Placing many styles looks up a few names for each, not all of the list, and gives what is
    /// found, reused under a numbered name or added.
    #[test]
    fn placing_styles_looks_up_a_few_names_for_each() {
        const N: usize = 300;
        let style = |name: String, size: usize| TextStyleDef::new(name, Map::from_iter([("size".to_string(), json!(size))]));
        let mut list: Vec<TextStyleDef> = (0..N).map(|i| style(format!("Body{i}"), i)).collect();
        let mut names = NameList::of(list.iter().map(|s| s.name.as_str()));
        let same = |a: &TextStyleDef, b: &TextStyleDef| a == b;
        for i in 0..N {
            // The list's own, another definition of its name, that one again, and a new name.
            assert!(matches!(place(&mut list, &mut names, &style(format!("Body{i}"), i), false, same), Placed::Existing));
            let other = style(format!("Body{i}"), N + i);
            assert_eq!(place(&mut list, &mut names, &other, false, same).new_name(&other.name), Some(format!("Body{i} 2")));
            assert!(matches!(place(&mut list, &mut names, &other, false, same), Placed::Reused(n) if n == format!("Body{i} 2")));
            assert!(matches!(place(&mut list, &mut names, &style(format!("New{i}"), i), false, same), Placed::Added));
        }
        assert_eq!(list.len(), 3 * N);
        let reads = names.reads.get();
        assert!(reads <= 20 * N, "{reads} names read");
    }

    /// Pattern `name` with a tile `size` points wide.
    fn pattern(name: &str, size: f64) -> PatternDef {
        PatternDef { tile: craft_geom::Rect::new(0.0, 0.0, size, size), ..PatternDef::new(name, vec![]) }
    }

    /// Pasted patterns take free names that no swatch has either, without searching the swatches.
    #[test]
    fn pasted_patterns_are_named_without_a_search_of_the_swatches() {
        const N: usize = 60;
        let mut d = Document::new(100.0, 100.0);
        d.patterns = vec![pattern("Dots0", 4.0)];
        d.swatches = vec![Swatch { name: "Dots1".into(), paint: Paint::solid(Color::BLACK), global: false, spot: false }].into();
        let patterns: Vec<PatternDef> = (0..N).map(|i| pattern(&format!("Dots{i}"), 8.0)).collect();
        let mut used = Used::default();
        used.names.entry(Res::Pattern).or_default().extend(patterns.iter().map(|p| p.name.clone()));
        let clip = Clipboard { patterns, ..Clipboard::default() };
        let before = vectorcraft_doc::swatches::swatch_scans();
        clip.import_used(&mut d, &used, &SwatchChoices::default(), false).unwrap();
        assert_eq!(vectorcraft_doc::swatches::swatch_scans() - before, 0);
        let sorted = |mut names: Vec<String>| {
            names.sort_unstable();
            names
        };
        let expected = sorted((0..N).map(|i| if i < 2 { format!("Dots{i} 2") } else { format!("Dots{i}") }).collect());
        assert_eq!(sorted(d.patterns.iter().skip(1).map(|p| p.name.clone()).collect()), expected);
        assert_eq!(sorted(d.swatches.iter().skip(1).map(|w| w.name.clone()).collect()), expected);
        // Pasted again, each is the one the first paste added.
        let again = clip.import_used(&mut d, &used, &SwatchChoices::default(), false).unwrap();
        assert_eq!((again.added, d.patterns.len()), (0, N + 1));
    }

    /// Of two symbols with one name an instance draws the first, so a pasted symbol is that one only
    /// when it has the first one's art, and one with the second one's art comes in under another name.
    #[test]
    fn a_pasted_symbol_is_compared_with_the_first_of_two_with_its_name() {
        use vectorcraft_doc::NodeId;

        let glow = |width: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, width, 10.0));
            Symbol { dynamic: false, name: "Glow".into(), art: Arc::new(Node::path(NodeId(1), path, Appearance::default_art())) }
        };
        let mut d = Document::new(100.0, 100.0);
        d.symbols = vec![glow(10.0), glow(20.0)];
        let mut used = Used::default();
        used.names.entry(Res::Symbol).or_default().insert("Glow".to_string());
        for (width, name) in [(10.0, "Glow"), (20.0, "Glow 2")] {
            let clip = Clipboard { symbols: vec![glow(width)], ..Clipboard::default() };
            // As one of a loop of definitions that use each other.
            let same = Def::Symbol(&clip.symbols[0], None).same_in(&d, &mut HeldNames::default(), "Glow", &clip, &Imported::default());
            assert_eq!(same, name == "Glow", "{width}");
            let out = clip.import_used(&mut d, &used, &SwatchChoices::default(), false).unwrap();
            assert_eq!(out.relink.renamed(Res::Symbol, "Glow"), name, "{width}");
            let art = d.symbol(name).map(|s| comparable_art(&s.art));
            assert_eq!(art, Some(comparable_art(&clip.symbols[0].art)), "{width}");
        }
        assert_eq!(d.symbols.len(), 3);

        // Copied from a document with two of one name, the instances keep drawing the first.
        for (widths, added, name) in [([10.0, 30.0], 1, "Glow"), ([40.0, 50.0], 2, "Glow 4")] {
            let clip = Clipboard { symbols: widths.map(glow).to_vec(), ..Clipboard::default() };
            let out = clip.import_used(&mut d, &used, &SwatchChoices::default(), false).unwrap();
            assert_eq!((out.added, out.relink.renamed(Res::Symbol, "Glow").as_str()), (added, name), "{widths:?}");
            let art = d.symbol(name).map(|s| comparable_art(&s.art));
            assert_eq!(art, Some(comparable_art(&clip.symbols[0].art)), "{widths:?}");
        }
    }

    /// Each of two loaded styles with one name is listed under the name it has in the document.
    #[test]
    fn loaded_styles_with_one_name_are_each_listed() {
        let body = |size: usize| TextStyleDef::new("Body", Map::from_iter([("size".to_string(), json!(size))]));
        let mut src = Document::new(100.0, 100.0);
        src.char_styles = vec![body(10), body(20)].into();
        let mut d = Document::new(100.0, 100.0);
        for added in [true, false] {
            let (loaded, _) = import_text_styles(&src, &mut d, true, false).unwrap();
            let loaded: Vec<(&str, bool)> = loaded.iter().map(|s| (s.name.as_str(), s.added)).collect();
            assert_eq!(loaded, [("Body", added), ("Body 2", added)]);
        }
    }

    /// Image keys near `key` are the key and those numbered after it, whatever sorts between them.
    #[test]
    fn image_copies_are_the_key_and_what_starts_with_it_and_a_space() {
        let keys = ["a", "ab", "a 2", "a!", "a 10", "b", "a 2 2"];
        let images: BTreeMap<String, ImageBlob> = keys.iter().map(|k| (k.to_string(), ImageBlob::png(vec![]))).collect();
        assert_eq!(image_copies(&images, "a").collect::<Vec<_>>(), ["a", "a 10", "a 2", "a 2 2"]);
        assert_eq!(image_copies(&images, "a 2").collect::<Vec<_>>(), ["a 2", "a 2 2"]);
        assert_eq!(image_copies(&images, "c").count(), 0);
    }

    /// Dynamic symbol `name`, whose art holds an instance of symbol `nested`.
    fn holding(name: &str, nested: &str) -> Symbol {
        use vectorcraft_doc::NodeId;
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: nested.into(), xf: craft_geom::Affine::IDENTITY });
        Symbol { name: name.into(), art: Arc::new(Node::group(NodeId(1), vec![Arc::new(instance)])), dynamic: true }
    }

    /// The objects of one document that are copied one after another each bring the resources they use, in the
    /// order of the document's lists, and the names in the lists are read once for all of them.
    #[test]
    fn objects_copied_one_after_another_each_bring_what_they_use() {
        use vectorcraft_doc::NodeId;
        let ink = |name: &str, tint: f32| Paint::Solid { color: Color::gray(0.5), swatch: Some(name.into()), tint };
        let painted = |paint: Paint| {
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            Node::path(NodeId(1), square, Appearance::basic(paint, Paint::None, 0.0))
        };
        let tile = |name: &str, paint: Paint| PatternDef::new(name, vec![Arc::new(painted(paint))]);
        let mut d = Document::new(100.0, 100.0);
        let half = Swatch { name: "Half ink".into(), paint: ink("Ink", 0.5), global: false, spot: false };
        d.swatches = vec![gray("Sky", 0.2), half, gray("Ink", 0.1), gray("Alone", 0.4), gray("Ink", 0.9)].into();
        d.swatch_groups = vec![vectorcraft_color::SwatchGroup { name: "Sea".into(), swatches: vec![gray("Deep", 0.6)] }].into();
        // The stripes are painted with the dots, and two patterns have that name.
        d.patterns = vec![tile("Stripes", pattern_paint("Dots")), tile("Dots", ink("Ink", 1.0)), tile("Dots", ink("Sky", 1.0))];
        let dot = Symbol { name: "Dot".into(), art: Arc::new(painted(ink("Sky", 1.0))), dynamic: false };
        d.symbols = vec![dot, holding("Card", "Dot")];
        let deep = GraphicStyle { appearance: Appearance::basic(ink("Deep", 1.0), Paint::None, 0.0), ..style("Diver", 2, 1.0) };
        d.graphic_styles = vec![style("Glow", 1, 0.5), deep].into();
        let card = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY });
        let mut styled = painted(Paint::None);
        styled.extras_mut().graphic_style = Some(2);

        // Each object with the names of its swatches, patterns, symbols and graphic styles.
        let objects: [(Node, [&[&str]; 4]); _] = [
            (painted(ink("Ink", 0.5)), [&["Half ink", "Ink", "Ink"], &[], &[], &[]]),
            (painted(pattern_paint("Stripes")), [&["Sky", "Ink", "Ink"], &["Stripes", "Dots", "Dots"], &[], &[]]),
            (painted(ink("Deep", 1.0)), [&["Deep"], &[], &[], &[]]),
            (card, [&["Sky"], &[], &["Dot", "Card"], &[]]),
            (painted(Paint::solid(Color::BLACK)), [&[], &[], &[], &[]]),
            (styled, [&["Deep"], &[], &[], &["Diver"]]),
            (painted(ink("Ink", 0.25)), [&["Ink", "Ink"], &[], &[], &[]]),
        ];
        let library = OnceCell::new();
        let gatherer = Gatherer::of(&d, &library);
        let before = counts::names_read();
        for (i, (object, brought)) in objects.into_iter().enumerate() {
            let clip = gatherer.gather(vec![object.clone()]);
            assert_eq!(clip.nodes, [object], "object {i}");
            let swatches: Vec<&str> = clip.swatches.iter().map(|w| w.name.as_str()).collect();
            let patterns: Vec<&str> = clip.patterns.iter().map(|p| p.name.as_str()).collect();
            let symbols: Vec<&str> = clip.symbols.iter().map(|s| s.name.as_str()).collect();
            let styles: Vec<&str> = clip.graphic_styles.iter().map(|g| g.name.as_str()).collect();
            assert_eq!([swatches, patterns, symbols, styles], brought.map(<[&str]>::to_vec), "object {i}");
        }
        let (read, held) = (counts::names_read() - before, d.swatches_iter().count() + d.patterns.len() + d.symbols.len());
        assert!(read <= held, "{read} names read, {held} in the document");

        // An object that is copied with the art of placed files finds and takes its resources in one read too.
        let before = counts::names_read();
        let (clip, art) = Clipboard::gather_with_placed(&d, vec![painted(pattern_paint("Stripes"))], &|_| None);
        let (read, held) = (counts::names_read() - before, d.swatches_iter().count() + d.patterns.len());
        assert!(read <= held, "{read} names read with placed files, {held} in the document");
        assert_eq!((clip.patterns.len(), clip.swatches.len(), art.len()), (3, 3, 0));
    }

    /// A square of 10 pt with the look `look`.
    fn square(look: Appearance) -> Node {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        Node::path(vectorcraft_doc::NodeId(1), path, look)
    }

    /// An art brush that draws a square filled with `fill`.
    fn square_brush(name: &str, fill: Paint) -> Brush {
        let art = square(Appearance::basic(fill, Paint::None, 0.0));
        Brush { name: name.into(), kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() }) }
    }

    /// A pattern of a square that is stroked with brush `brush`, in a tile of the size `size`.
    fn brushed_pattern(name: &str, size: f64, brush: &str) -> PatternDef {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some(brush.into());
        PatternDef { art: vec![Arc::new(square(look))], ..pattern(name, size) }
    }

    /// Brings all patterns of `src` into `d` one after another, with the lookups that they share.
    fn import_patterns_in_turn(src: &Document, d: &mut Document) {
        let library = OnceCell::new();
        let gatherer = Gatherer::of(src, &library);
        let mut cache = ImportCache::default();
        for p in &src.patterns {
            let clip = gatherer.gather(vec![square(Appearance::basic(pattern_paint(&p.name), Paint::None, 0.0))]);
            clip.try_import_with(d, &SwatchChoices::add_all(), false, &mut cache).unwrap();
        }
    }

    /// A number that one import leaves for a reserved swatch is free for the next import, which reserves no name.
    #[test]
    fn a_number_left_for_a_reserved_swatch_is_free_for_the_next_import() {
        let (mut d, mut cache) = (Document::new(100.0, 100.0), ImportCache::default());
        d.patterns.push(pattern("Tile", 10.0));
        let kept = Swatch { name: "Tile 2".into(), paint: Paint::solid(Color::BLACK), global: false, spot: false };
        let reserving = SwatchChoices::add_all().reserving(&Arc::new(BTreeMap::from([(kept.name.clone(), kept)])));
        for (size, choices) in [(20.0, reserving), (30.0, SwatchChoices::add_all())] {
            let mut src = Document::new(100.0, 100.0);
            src.patterns.push(pattern("Tile", size));
            let clip = Clipboard::gather(&src, vec![square(Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0))]);
            clip.try_import_with(&mut d, &choices, false, &mut cache).unwrap();
        }
        let held: Vec<(&str, f64)> = d.patterns.iter().map(|p| (p.name.as_str(), p.width())).collect();
        assert_eq!(held, [("Tile", 10.0), ("Tile 3", 20.0), ("Tile 2", 30.0)]);
    }

    /// Patterns that are imported one after another, each with a brush of its own, read the names of the
    /// document's brushes a few times, not once for each pattern.
    #[test]
    fn patterns_that_each_bring_a_brush_read_the_names_of_the_brushes_a_few_times() {
        const HELD: usize = 200;
        const BROUGHT: usize = 20;
        let brushes = |name: &str, count: usize| -> Vec<Brush> {
            (0..count).map(|i| square_brush(&format!("{name}{i}"), Paint::solid(Color::gray(i as f32 / 1000.0)))).collect()
        };
        let (mut src, mut d) = (Document::new(100.0, 100.0), Document::new(100.0, 100.0));
        vectorcraft_brush::store(&mut src, &brushes("Nib", BROUGHT));
        src.patterns = (0..BROUGHT).map(|i| brushed_pattern(&format!("Tile{i}"), 20.0 + i as f64, &format!("Nib{i}"))).collect();
        vectorcraft_brush::store(&mut d, &brushes("Own", HELD));
        let before = counts::names_read();
        import_patterns_in_turn(&src, &mut d);
        let read = counts::names_read() - before;
        assert!(read <= 3 * (HELD + 4 * BROUGHT), "{read} names read, {HELD} brushes in the document");
        let names = |name: &str| (0..BROUGHT).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
        let library = vectorcraft_brush::library(&d);
        assert_eq!(library.iter().skip(HELD).map(|b| b.name.clone()).collect::<Vec<_>>(), names("Nib"));
        assert_eq!(d.patterns.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), names("Tile"));
    }

    /// A brush that one import brings is found again by the next import that shares its lookups, in the art that
    /// the document stores: the color of that art has another name there.
    #[test]
    fn the_next_import_finds_the_brush_that_the_one_before_it_brought() {
        let mut src = Document::new(100.0, 100.0);
        src.swatches = vec![gray("Ink", 0.2)].into();
        let ink = Paint::Solid { color: Color::gray(0.2), swatch: Some("Ink".into()), tint: 1.0 };
        vectorcraft_brush::store(&mut src, &[square_brush("Nib", ink)]);
        src.patterns = vec![brushed_pattern("One", 20.0, "Nib"), brushed_pattern("Two", 30.0, "Nib")];
        // The document has another color under the name of the brush's.
        let mut d = Document::new(100.0, 100.0);
        d.swatches = vec![gray("Ink", 0.9)].into();
        import_patterns_in_turn(&src, &mut d);
        let linked = |n: &Node| match n.appearance.fill_paint() {
            Paint::Solid { swatch, .. } => swatch,
            _ => None,
        };
        let brought = vectorcraft_brush::library(&d).into_iter().filter(|b| b.name.starts_with("Nib"));
        let brought: Vec<(String, Vec<Option<String>>)> = brought.map(|b| (b.name.clone(), b.art().into_iter().map(linked).collect())).collect();
        assert_eq!(brought, [("Nib".to_string(), vec![Some("Ink 2".to_string())])]);
        assert_eq!(d.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
    }

    /// A brush with an image in its art is found again by the next import too, in the library as the document
    /// stores it then.
    #[test]
    fn the_next_import_reuses_a_brush_that_holds_an_image() {
        use vectorcraft_doc::NodeId;

        let (mut src, mut d) = (Document::new(100.0, 100.0), Document::new(100.0, 100.0));
        src.swatches = vec![gray("Ink", 0.2)].into();
        d.swatches = vec![gray("Ink", 0.9)].into();
        let ink = Paint::Solid { color: Color::gray(0.2), swatch: Some("Ink".into()), tint: 1.0 };
        let image = Node::new(
            NodeId(2),
            NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                key: "Photo".into(),
                width: 4,
                height: 4,
                xf: craft_geom::Affine::IDENTITY,
                link: Some(vectorcraft_doc::LinkInfo::new("/art/photo.png")),
                placement: Default::default(),
                pixels: None,
            })),
        );
        let colored = square(Appearance::basic(ink, Paint::None, 0.0));
        let art = Node::group(NodeId(3), vec![Arc::new(colored), Arc::new(image)]);
        let brush =
            Brush { name: "Photo Nib".into(), kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() }) };
        vectorcraft_brush::store(&mut src, &[brush]);
        vectorcraft_brush::store(&mut d, &[]);
        src.patterns = vec![brushed_pattern("One", 20.0, "Photo Nib"), brushed_pattern("Two", 30.0, "Photo Nib")];
        import_patterns_in_turn(&src, &mut d);
        let library = vectorcraft_brush::library(&d);
        assert_eq!(library.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Photo Nib"]);
        let strokes: Vec<_> = d.patterns.iter().map(|p| p.art[0].appearance.stroke().unwrap().brush.as_deref()).collect();
        assert_eq!(strokes, [Some("Photo Nib"), Some("Photo Nib")]);
    }

    /// Laying out an import that drew a symbol's graphs again can change the stored brushes. The next import compares
    /// its brush with the one that the document stores then, and adds its own where they differ.
    #[test]
    fn the_next_import_compares_the_brushes_as_laying_out_left_them() {
        for (redrawn, strokes) in [(false, ["Nib", "Nib"]), (true, ["Nib", "Nib 2"])] {
            let (mut src, mut d) = (Document::new(100.0, 100.0), Document::new(100.0, 100.0));
            vectorcraft_brush::store(&mut src, &[square_brush("Nib", Paint::solid(Color::gray(0.2)))]);
            src.patterns = vec![brushed_pattern("One", 20.0, "Nib"), brushed_pattern("Two", 30.0, "Nib")];
            let library = OnceCell::new();
            let gatherer = Gatherer::of(&src, &library);
            let mut cache = ImportCache::default();
            for p in &src.patterns {
                let clip = gatherer.gather(vec![square(Appearance::basic(pattern_paint(&p.name), Paint::None, 0.0))]);
                let mut imported = clip.try_import_with(&mut d, &SwatchChoices::add_all(), false, &mut cache).unwrap();
                if redrawn && p.name == "One" {
                    vectorcraft_brush::store(&mut d, &[square_brush("Nib", Paint::solid(Color::gray(0.5)))]);
                    let old = square(Appearance::basic(Paint::None, Paint::None, 0.0));
                    imported.redrawn_symbols.insert("Chart".into(), Arc::new(old));
                }
                cache.laid_out(&imported);
            }
            let drawn: Vec<_> = d.patterns.iter().map(|p| p.art[0].appearance.stroke().unwrap().brush.as_deref()).collect();
            assert_eq!(drawn, strokes.map(Some), "redrawn: {redrawn}");
        }
    }

    /// The names of a loop are tried in the paste's own renames, which are as they were afterwards,
    /// whether the document has the loop or not.
    #[test]
    fn trying_the_names_of_a_loop_leaves_the_renames_as_they_were() {
        let clip = Clipboard { symbols: vec![holding("Hen", "Egg"), holding("Egg", "Hen")], ..Clipboard::default() };
        let looped: Vec<Def<'_>> = clip.symbols.iter().map(|s| Def::Symbol(s, None)).collect();
        let resources = clip.defs(&clip.graph_designs);
        let (mut had, mut other) = (Document::new(100.0, 100.0), Document::new(100.0, 100.0));
        had.symbols = clip.symbols.clone();
        other.symbols = vec![holding("Hen", "Egg"), holding("Egg", "Nest")];
        let earlier = BTreeMap::from([(Res::Symbol, BTreeMap::from([("Hen".to_string(), "Hen 7".to_string())]))]);
        for (d, found) in [(&had, Some(vec!["Hen".to_string(), "Egg".to_string()])), (&other, None)] {
            for renames in [BTreeMap::new(), earlier.clone()] {
                let mut out = Imported { relink: Relink { renames: renames.clone(), ..Relink::default() }, ..Imported::default() };
                assert_eq!(names_of_loop(d, &looped, &clip, &mut out, &resources, &mut HeldNames::default()), found);
                assert_eq!(out.relink.renames, renames);
            }
        }
    }

    /// A pasted variant is linked to its base symbol when the symbol that replaces the nested one
    /// comes in with the same paste, after another variant has been linked.
    #[test]
    fn a_pasted_variant_is_linked_when_its_replacement_symbol_comes_in_with_it() {
        use vectorcraft_doc::{SymbolSwap, SymbolVariant};
        let mut d = Document::new(100.0, 100.0);
        let plain = |name: &str| Symbol { name: name.into(), art: Arc::new(Node::group(vectorcraft_doc::NodeId(1), vec![])), dynamic: false };
        d.symbols = vec![holding("Card", "Dot"), plain("Dot"), plain("Star")];
        let swap =
            |symbol: &str| SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: symbol.into(), scale: [1.0, 1.0] }] };
        let clip = Clipboard {
            symbols: vec![holding("Card with Star", "Star"), plain("Sun"), holding("Card with Sun", "Sun")],
            symbol_variants: BTreeMap::from([("Card with Star".to_string(), swap("Star")), ("Card with Sun".to_string(), swap("Sun"))]),
            ..Clipboard::default()
        };
        let mut used = Used::default();
        used.names.entry(Res::Symbol).or_default().extend(clip.symbols.iter().map(|s| s.name.clone()));
        clip.import_used(&mut d, &used, &SwatchChoices::default(), true).unwrap();
        let expected = [("Card with Star".to_string(), swap("Star")), ("Card with Sun".to_string(), swap("Sun"))];
        assert_eq!(d.symbol_variants(), expected);
    }

    #[test]
    fn tints_are_used_by_swatch_and_amount() {
        let used = Used { tints: HashMap::from([("Ink".to_string(), HashSet::from([tint_key(0.5), tint_key(0.0)]))]), ..Used::default() };
        assert!(used.has_tint("Ink", 0.5) && used.has_tint("Ink", -0.0));
        assert!(!used.has_tint("Ink", 0.25) && !used.has_tint("Sky", 0.5));
    }

    /// Global swatch `name` of gray `k`.
    fn gray(name: &str, k: f32) -> Swatch {
        Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: false }
    }

    /// Pastes `swatches`, all used.
    fn import_all_swatches(d: &mut Document, swatches: Vec<Swatch>, choices: &SwatchChoices, same_doc: bool) -> Imported {
        let mut used = Used::default();
        used.names.entry(Res::Swatch).or_default().extend(swatches.iter().map(|w| w.name.clone()));
        let clip = Clipboard { swatches, ..Clipboard::default() };
        let mut out = Imported::default();
        clip.import_swatches(d, &used, choices, same_doc, &mut out, &mut None);
        out
    }

    /// [`import_all_swatches`] → what each one's objects link to, in order.
    fn paste_swatches(d: &mut Document, swatches: Vec<Swatch>, choices: &SwatchChoices, same_doc: bool) -> Vec<String> {
        let names: Vec<String> = swatches.iter().map(|w| w.name.clone()).collect();
        let out = import_all_swatches(d, swatches, choices, same_doc);
        names.iter().map(|n| out.relink.renamed(Res::Swatch, n)).collect()
    }

    /// The swatches a paste matches or numbers against, those in color groups and the groups' own
    /// names included.
    #[test]
    fn pasted_swatches_are_matched_by_name_and_numbered_past_what_the_document_has() {
        let mut d = Document::new(100.0, 100.0);
        d.swatches = vec![gray("Ink", 0.1), gray("Ink 3", 0.3)].into();
        let group = |name: &str, swatches: Vec<Swatch>| vectorcraft_color::SwatchGroup { name: name.into(), swatches };
        d.swatch_groups = vec![group("Sky", vec![gray("Ink 2", 0.2), gray("Ink 4", 0.3)]), group("Moss", vec![])].into();
        let add = SwatchChoices::add_all();
        // The first copy in the document's order, ungrouped ones before those in color groups.
        assert_eq!(paste_swatches(&mut d, vec![gray("Ink", 0.3)], &add, false), ["Ink 3"]);
        assert_eq!(paste_swatches(&mut d, vec![gray("Ink", 0.2)], &add, false), ["Ink 2"]);
        assert_eq!(d.swatches.len(), 2);
        // Another color of the name, then a group's name and a free one.
        let pasted = vec![gray("Ink", 0.9), gray("Moss", 0.5), gray("Clay", 0.6)];
        assert_eq!(paste_swatches(&mut d, pasted, &add, false), ["Ink 5", "Moss 2", "Clay"]);
        let names: Vec<&str> = d.swatches.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["Ink", "Ink 3", "Ink 5", "Moss 2", "Clay"]);
        // Merged, or back in their own document, they are the document's of the name.
        assert_eq!(paste_swatches(&mut d, vec![gray("Ink", 0.9)], &SwatchChoices::default(), false), ["Ink"]);
        assert_eq!(paste_swatches(&mut d, vec![gray("Ink", 0.9)], &add, true), ["Ink"]);
        assert_eq!(d.swatches.len(), 5);
    }

    #[test]
    fn pasted_swatches_are_found_without_a_search_for_each() {
        const N: usize = 200;
        let mut d = Document::new(100.0, 100.0);
        d.swatches = (0..N).map(|i| gray(&format!("Ink{i}"), 0.1)).collect::<Vec<_>>().into();
        // Half merge with the document's, half come in.
        let pasted: Vec<Swatch> = (0..N).map(|i| gray(&format!("Ink{}", i + N / 2), 0.9)).collect();
        let before = vectorcraft_doc::swatches::swatch_scans();
        paste_swatches(&mut d, pasted, &SwatchChoices::default(), false);
        // The index finds them: no name is compared with those of the document's swatches in turn.
        assert_eq!(vectorcraft_doc::swatches::swatch_scans() - before, 0);
        assert_eq!(d.swatches.len(), N + N / 2);
    }

    /// Copied from a document with several swatches of one name, objects keep the first of them.
    #[test]
    fn pasted_objects_keep_the_first_of_several_swatches_with_one_name() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let gradient = Swatch { global: false, paint, ..gray("Ink", 0.0) };
        let (dark, light) = (gray("Ink", 0.2), gray("Ink", 0.8));
        let named = |w: &Swatch, name: &str| Swatch { name: name.into(), ..w.clone() };
        let paste = |held: Vec<Swatch>, pasted: [&Swatch; 3]| {
            let mut d = Document::new(100.0, 100.0);
            d.swatches = held.into();
            let out = import_all_swatches(&mut d, pasted.map(Swatch::clone).to_vec(), &SwatchChoices::add_all(), false);
            assert_eq!(out.added, 3);
            // Each new name is listed, whether or not objects follow it.
            let listed: Vec<String> = out.renamed.iter().filter_map(|r| r["to"].as_str().map(String::from)).collect();
            (out.relink.renamed(Res::Swatch, "Ink"), listed, d.swatches.to_vec())
        };
        // Global swatches are placed before gradients, and each gets the next free name.
        let (link, listed, swatches) = paste(vec![], [&dark, &gradient, &light]);
        assert_eq!(link, "Ink");
        assert_eq!(listed, ["Ink 2", "Ink 3"]);
        assert_eq!(swatches, [dark.clone(), named(&light, "Ink 2"), named(&gradient, "Ink 3")]);
        let (link, listed, swatches) = paste(vec![gray("Ink", 0.5)], [&dark, &light, &gradient]);
        assert_eq!(link, "Ink 2");
        assert_eq!(listed, ["Ink 2", "Ink 3", "Ink 4"]);
        assert_eq!(swatches, [gray("Ink", 0.5), named(&dark, "Ink 2"), named(&light, "Ink 3"), named(&gradient, "Ink 4")]);
        // A gradient that comes first is the one the name stands for.
        let (link, _, swatches) = paste(vec![], [&gradient, &dark, &light]);
        assert_eq!(link, "Ink 3");
        assert_eq!(swatches, [dark.clone(), named(&light, "Ink 2"), named(&gradient, "Ink 3")]);
    }

    /// A name reserved for the swatch of a pattern that is found under another name is not taken by a
    /// second pattern of that name.
    #[test]
    fn a_second_pattern_of_a_name_leaves_the_name_reserved_for_the_first() {
        let mut d = Document::new(100.0, 100.0);
        d.patterns = vec![pattern("Dots 2 2", 4.0)];
        let own = Swatch { name: "Dots 2".into(), paint: pattern_paint("Dots 2"), global: false, spot: false };
        let choices = SwatchChoices::add_all().reserving(&Arc::new(BTreeMap::from([("Dots 2".to_string(), own)])));
        let mut used = Used::default();
        used.names.entry(Res::Pattern).or_default().insert("Dots 2".to_string());
        let clip = Clipboard { patterns: vec![pattern("Dots 2", 4.0), pattern("Dots 2", 8.0)], ..Clipboard::default() };
        let out = clip.import_used(&mut d, &used, &choices, false).unwrap();
        assert_eq!(out.relink.renamed(Res::Pattern, "Dots 2"), "Dots 2 2");
        assert_eq!(d.patterns, [pattern("Dots 2 2", 4.0), pattern("Dots 2 3", 8.0)]);
        assert!(d.swatch("Dots 2").is_none() && d.swatch("Dots 2 3").is_some());
        assert!(out.reserved_named);
    }

    /// Only the global and spot swatches the objects use are looked for among the document's, up to
    /// the last one found.
    #[test]
    fn swatch_conflicts_compare_no_more_swatches_than_needed() {
        let mut d = Document::new(100.0, 100.0);
        d.swatches = (0..100).map(|i| gray(&format!("Ink{i}"), 0.1)).collect::<Vec<_>>().into();
        let mut used = Used::default();
        used.names.entry(Res::Swatch).or_default().extend(["Ink1", "Ink3", "Ink5", "Sky"].map(String::from));
        // The conflicts of `swatches` and how many of the document's were compared.
        let conflicts = |swatches: Vec<Swatch>| {
            let clip = Clipboard { swatches, ..Clipboard::default() };
            let before = vectorcraft_doc::swatches::swatch_scans();
            let names: Vec<String> = clip.conflicts(&d, &used).into_iter().map(|(w, _)| w.name.clone()).collect();
            (names, vectorcraft_doc::swatches::swatch_scans() - before)
        };
        let process = Swatch { global: false, ..gray("Ink1", 0.9) };
        assert_eq!(conflicts(vec![]), (vec![], 0));
        // A process swatch, and a global one that no object uses.
        assert_eq!(conflicts(vec![process.clone(), gray("Ink2", 0.9)]), (vec![], 0));
        assert_eq!(conflicts(vec![process, gray("Ink3", 0.9)]), (vec!["Ink3".to_string()], 4));
        // The same color is no conflict.
        assert_eq!(conflicts(vec![gray("Ink5", 0.9), gray("Ink3", 0.1)]), (vec!["Ink5".to_string()], 6));
        // The document has no such swatch, in its color groups either.
        assert_eq!(conflicts(vec![gray("Sky", 0.9)]), (vec![], d.swatches_iter().count()));
    }

    /// Every numbered name a raster plate's swatch can get is found near it, shortened ones included.
    #[test]
    fn numbered_plate_swatches_are_found_near_their_name() {
        use vectorcraft_doc::separated::MAX_NAME;
        for len in [3, MAX_NAME - 22, MAX_NAME - 3, MAX_NAME] {
            let base = "R".repeat(len);
            let copies = [2, 37, 104].map(|i| numbered_swatch_name(&base, i, true));
            let mut d = Document::new(100.0, 100.0);
            d.swatches = copies.iter().map(|n| gray(n, 0.5)).chain([gray("Other", 0.5)]).collect::<Vec<_>>().into();
            assert_eq!(SwatchIndex::of(&d).near(&d, &base, true), copies, "a name of {len} bytes");
        }
    }

    #[test]
    fn a_swatch_index_drops_ungrouped_swatches_only() {
        let mut d = Document::new(100.0, 100.0);
        d.swatches = vec![gray("Ink", 0.1), gray("Ink 2", 0.2)].into();
        d.swatch_groups = vec![vectorcraft_color::SwatchGroup { name: "Sky".into(), swatches: vec![gray("Ink 3", 0.3)] }].into();
        let mut index = SwatchIndex::of(&d);
        assert_eq!(index.forget_ungrouped("Ink 2"), Some(1));
        assert_eq!(index.forget_ungrouped("Ink 2"), None);
        assert_eq!(index.forget_ungrouped("Ink 3"), None);
        assert_eq!(index.near(&d, "Ink", false), ["Ink", "Ink 3"]);
        assert!(index.get(&d, "Ink 2").is_none() && index.get(&d, "Ink 3").is_some());
        assert_eq!(index.get(&d, REGISTRATION), d.swatch(REGISTRATION));
        assert!(index.taken("Sky") && index.taken(REGISTRATION) && !index.taken("Ink 2"));
    }

    /// An index that is told of the swatches that left and of those that moved up is the one that the
    /// document gives when its swatches are read again.
    #[test]
    fn a_swatch_index_follows_the_swatches_that_move_up() {
        let names = ["Ink", "Sky", "Ink 2", "Ink 10", "Ink", "Ink 3"];
        let mut d = Document::new(100.0, 100.0);
        d.swatches = names.map(|name| gray(name, 0.1)).to_vec().into();
        d.swatch_groups = vec![vectorcraft_color::SwatchGroup { name: "Sea".into(), swatches: vec![gray("Ink 4", 0.3)] }].into();
        let mut index = SwatchIndex::of(&d);
        // Sky and the first numbered copy leave, and the swatches behind them move up by two.
        assert_eq!((index.forget_ungrouped("Sky"), index.forget_ungrouped("Ink 2")), (Some(1), Some(2)));
        d.swatches.drain(1..3);
        for (from, name) in names.iter().enumerate().skip(3) {
            index.moved(name, from, from - 2);
        }
        let read_again = SwatchIndex::of(&d);
        let copies = |index: &SwatchIndex| {
            let held = index.copies.iter().filter(|(_, places)| !places.is_empty());
            held.map(|(base, places)| (base.clone(), places.clone())).collect::<BTreeMap<_, _>>()
        };
        assert_eq!(index.at, read_again.at);
        assert_eq!(copies(&index), copies(&read_again));
        assert_eq!(index.at.get("Ink 3"), Some(&(0, 3)));
        assert_eq!(index.near(&d, "Ink", false), ["Ink", "Ink 10", "Ink 3", "Ink 4"]);
    }

    /// Graphic style `name` whose look is its opacity.
    fn style(name: &str, id: u32, opacity: f32) -> GraphicStyle {
        GraphicStyle {
            name: name.into(),
            appearance: Appearance::default(),
            id,
            opacity,
            blend: Default::default(),
            isolate: false,
            knockout: Default::default(),
            unit_box: false,
        }
    }

    /// Pastes `styles` into `d` → the id each one's objects follow there, in order.
    fn paste_styles(d: &mut Document, styles: Vec<GraphicStyle>, same_doc: bool) -> Vec<Option<u32>> {
        let ids: Vec<u32> = styles.iter().map(|g| g.id).collect();
        let used = Used { styles: ids.iter().copied().collect(), ..Used::default() };
        let clip = Clipboard { graphic_styles: styles, ..Clipboard::default() };
        let mut out = Imported::default();
        clip.import_graphic_styles(d, &used, same_doc, &mut out, &mut None);
        ids.iter().map(|id| out.relink.styles.get(id).copied()).collect()
    }

    #[test]
    fn pasted_graphic_styles_are_matched_by_name_and_look_and_numbered_when_new() {
        let mut d = Document::new(100.0, 100.0);
        d.graphic_styles = vec![style("Glow", 1, 0.5), style("Glow 2", 2, 0.7), style("Plain", 0, 0.9)].into();
        let pasted = vec![
            // The look of the numbered copy the document has.
            style("Glow", 11, 0.7),
            // A third look of the name, then the same one again.
            style("Glow", 12, 0.3),
            style("Glow", 13, 0.3),
            // The document's own, which has no id until now.
            style("Plain", 14, 0.9),
            style("New", 15, 0.1),
        ];
        assert_eq!(paste_styles(&mut d, pasted, false), [2, 3, 3, 4, 5].map(Some));
        let now: Vec<(&str, u32)> = d.graphic_styles.iter().map(|g| (g.name.as_str(), g.id)).collect();
        assert_eq!(now, [("Glow", 1), ("Glow 2", 2), ("Plain", 4), ("Glow 3", 3), ("New", 5)]);
    }

    /// Back in its own document a style is the one of its id, else the one of its name, whatever
    /// their looks are now.
    #[test]
    fn graphic_styles_pasted_into_their_own_document_are_found_by_id_then_by_name() {
        let mut d = Document::new(100.0, 100.0);
        d.graphic_styles = vec![style("Glow", 1, 0.5), style("Renamed since", 2, 0.7)].into();
        let ids = paste_styles(&mut d, vec![style("Copied", 2, 0.2), style("Glow", 9, 0.2)], true);
        assert_eq!(ids, [Some(2), Some(1)]);
        assert_eq!(d.graphic_styles.len(), 2);
    }

    /// Numbering many styles of one name reads a few names for each, not all of them.
    #[test]
    fn numbering_graphic_styles_looks_up_a_few_names_for_each() {
        const N: usize = 300;
        let numbered = |i: usize| if i == 1 { "Glow".to_string() } else { format!("Glow {i}") };
        let have: Vec<GraphicStyle> = (1..=N).map(|i| style(&numbered(i), 0, 1.0)).collect();
        let mut index = StyleIndex::of(&have);
        for i in N + 1..=2 * N {
            let name = index.names.free_name("Glow", |_| false);
            assert_eq!(name, numbered(i));
            index.push(&name, 0);
        }
        let reads = index.names.reads.get();
        assert!(reads <= 6 * N, "{reads} names read");
    }

    /// The highest id there can be leaves the first free one below it.
    #[test]
    fn a_graphic_style_gets_a_free_id_when_the_highest_is_taken() {
        let mut d = Document::new(100.0, 100.0);
        d.graphic_styles = vec![style("Low", 1, 0.5), style("High", u32::MAX, 0.7)].into();
        assert_eq!(paste_styles(&mut d, vec![style("New", 7, 0.1)], false), [Some(2)]);
    }

    /// Art counts as a user of a symbol when it places it, also through another symbol or a pattern, and
    /// not when it places only others.
    #[test]
    fn art_users_are_those_that_reach_the_symbol() {
        let mut d = Document::new(100.0, 100.0);
        let square = |d: &mut Document| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let place = |d: &mut Document, name: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Default::default() });
        let mut marked = square(&mut d);
        marked.name = Some("Marked".into());
        for (name, art) in [("Holds", marked), ("Plain", square(&mut d)), ("Nested", place(&mut d, "Holds")), ("Apart", place(&mut d, "Plain"))] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        for (name, inside) in [("Tile", "Nested"), ("Plain tile", "Apart")] {
            let art = place(&mut d, inside);
            d.patterns.push(PatternDef::new(name, vec![Arc::new(art)]));
        }
        let mut filled = |name: &str| {
            let mut n = square(&mut d);
            n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: name.into(), xf: Default::default() };
            n
        };
        let (tile, plain_tile) = (filled("Tile"), filled("Plain tile"));
        let mut art = vec![(tile, true), (plain_tile, false), (square(&mut d), false)];
        for (name, uses) in [("Holds", true), ("Plain", false), ("Nested", true), ("Apart", false), ("Missing", false)] {
            art.push((place(&mut d, name), uses));
        }
        let users = ArtUsers::of(&d, |n| n.name.as_deref() == Some("Marked"));
        let found: Vec<bool> = art.iter().map(|(n, _)| users.includes(n)).collect();
        let expected: Vec<bool> = art.iter().map(|(_, uses)| *uses).collect();
        assert_eq!(found, expected);
    }
}

#[cfg(test)]
mod separated_tests {
    use super::*;
    use vectorcraft_doc::separated::{InkPlate, MAX_NAME, Separated};

    /// Native spot samples with the supplied names and equal swatch colors.
    fn ink_clipboard(names: &[String]) -> (Clipboard, Used) {
        let plates = names
            .iter()
            .enumerate()
            .map(|(i, name)| InkPlate { name: name.clone(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![64 * (i as u8 + 1)] })
            .collect();
        let separated = Separated::new(1, 1, plates).unwrap();
        let blob = vectorcraft_doc::ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
        let swatches = names
            .iter()
            .map(|name| Swatch { name: name.clone(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true })
            .collect();
        let clip = Clipboard { images: BTreeMap::from([("ink".into(), blob)]), swatches, ..Default::default() };
        let mut used = Used::default();
        used.names.entry(Res::Image).or_default().insert("ink".into());
        used.names.entry(Res::Swatch).or_default().extend(names.iter().cloned());
        (clip, used)
    }

    /// Paste the clipboard's resources with Add selected for every swatch conflict.
    fn paste_inks(clip: &Clipboard, used: &Used, d: &mut Document) -> Imported {
        let mut out = Imported::default();
        clip.import_swatches(d, used, &SwatchChoices::add_all(), false, &mut out, &mut None);
        clip.import_images(d, used, false, &mut out).unwrap();
        out
    }

    #[test]
    fn pasted_raster_swatches_distinguish_legacy_prefixes_from_numbered_aliases() {
        for (len, reusable) in [(MAX_NAME - 25, true), (MAX_NAME - 24, false), (MAX_NAME - 21, false), (MAX_NAME - 20, true)] {
            let name = "A".repeat(len);
            let (clip, used) = ink_clipboard(std::slice::from_ref(&name));
            let mut d = Document::new(10.0, 10.0);
            let alias = format!("{name} 2");
            d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..clip.swatches[0].clone() });
            d.swatches.push(Swatch { name: alias.clone(), ..clip.swatches[0].clone() });
            let first = paste_inks(&clip, &used, &mut d);
            let pasted_name = first.relink.renamed(Res::Swatch, &name);
            assert_eq!(pasted_name == alias, reusable, "source name length {len}");
            let repeated = paste_inks(&clip, &used, &mut d);
            assert_eq!(repeated.relink.renamed(Res::Swatch, &name), pasted_name);
            assert_eq!(repeated.relink.renamed(Res::Image, "ink"), first.relink.renamed(Res::Image, "ink"));
        }
    }

    /// Equal prefixes and equal colors still denote distinct inks after source swatches move.
    #[test]
    fn pasted_long_ink_names_keep_their_identity_when_swatches_are_reordered() {
        let names = [format!("{}A", "S".repeat(MAX_NAME - 1)), format!("{}B", "S".repeat(MAX_NAME - 1))];
        let (mut clip, used) = ink_clipboard(&names);
        let mut d = Document::new(10.0, 10.0);
        for swatch in &clip.swatches {
            d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..swatch.clone() });
        }
        let first = paste_inks(&clip, &used, &mut d);
        let original = d.images[&first.relink.renamed(Res::Image, "ink")].separated().unwrap();
        assert_ne!(original.plates[0].name, original.plates[1].name);
        let counts = (d.swatches.len(), d.images.len());
        clip.swatches.reverse();
        let repeated = paste_inks(&clip, &used, &mut d);
        let pasted = d.images[&repeated.relink.renamed(Res::Image, "ink")].separated().unwrap();
        assert_eq!(pasted.plates, original.plates, "reordering source swatches cannot swap the stored ink identities");
        assert_eq!((d.swatches.len(), d.images.len()), counts);
    }

    /// A source name that resembles another ink's tagged copy must keep its own identity.
    #[test]
    fn pasted_tag_shaped_ink_names_keep_their_own_plate() {
        let name = "S".repeat(MAX_NAME);
        let (probe, used) = ink_clipboard(std::slice::from_ref(&name));
        let mut d = Document::new(10.0, 10.0);
        d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..probe.swatches[0].clone() });
        let first = paste_inks(&probe, &used, &mut d);
        let alias = first.relink.renamed(Res::Swatch, &name);
        let other = alias.rsplit_once(' ').unwrap().0.to_string();
        assert_ne!(other, name);
        let (mut clip, used) = ink_clipboard(&[name, other]);
        d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..clip.swatches[1].clone() });
        let result = paste_inks(&clip, &used, &mut d);
        let original = d.images[&result.relink.renamed(Res::Image, "ink")].separated().unwrap();
        assert_eq!(original.plates[0].name, alias);
        assert_ne!(original.plates[0].name, original.plates[1].name);
        assert_eq!(original.plates[0].data, [64]);
        assert_eq!(original.plates[1].data, [128]);
        let counts = (d.swatches.len(), d.images.len());
        clip.swatches.reverse();
        let result = paste_inks(&clip, &used, &mut d);
        let repeated = d.images[&result.relink.renamed(Res::Image, "ink")].separated().unwrap();
        assert_eq!(repeated.plates, original.plates);
        assert_eq!((d.swatches.len(), d.images.len()), counts);
    }

    /// A raster must leave an incoming artwork swatch's original name available to it.
    #[test]
    fn pasted_plate_names_do_not_take_incoming_artwork_swatch_names() {
        let name = "SpotRed".to_string();
        let (mut clip, mut used) = ink_clipboard(std::slice::from_ref(&name));
        let artwork = "SpotRed 2".to_string();
        clip.swatches.push(Swatch { name: artwork.clone(), ..clip.swatches[0].clone() });
        used.names.entry(Res::Swatch).or_default().insert(artwork.clone());
        let mut d = Document::new(10.0, 10.0);
        d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..clip.swatches[0].clone() });
        let result = paste_inks(&clip, &used, &mut d);
        let plate = &d.images[&result.relink.renamed(Res::Image, "ink")].separated().unwrap().plates[0];
        assert_ne!(plate.name, artwork);
        assert_eq!(result.relink.renamed(Res::Swatch, &artwork), artwork);
        assert!(d.swatch(&plate.name).is_some_and(|w| w.spot));
        assert!(d.swatch(&artwork).is_some_and(|w| w.spot));
        assert_eq!(plate.data, [64]);
    }

    #[test]
    fn pasted_rasters_reserve_destination_link_mappings() {
        let (clip, used) = ink_clipboard(&["SpotRed".to_string()]);
        let mut d = Document::new(10.0, 10.0);
        d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..clip.swatches[0].clone() });
        let mut link = vectorcraft_doc::links::LinkInfo::new("/images/linked.tiff");
        link.plate_names.insert("Stored".into(), "SpotRed 2".into());
        let image = vectorcraft_doc::ImageObject {
            key: "missing".into(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::IDENTITY,
            link: Some(link),
            placement: Default::default(),
            pixels: None,
        };
        let id = d.alloc_id();
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();

        let result = paste_inks(&clip, &used, &mut d);
        let plate = &d.images[&result.relink.renamed(Res::Image, "ink")].spot_plates()[0];
        assert!(d.swatch(&plate.0).is_some_and(|swatch| swatch.spot));
        assert!(d.swatch("SpotRed 2").is_none());
    }

    #[test]
    fn pasted_raster_swatches_ignore_unused_destination_blobs() {
        let (clip, used) = ink_clipboard(&["SpotRed".to_string()]);
        let mut d = Document::new(10.0, 10.0);
        d.images.insert("unused".into(), clip.images["ink"].clone());
        let result = paste_inks(&clip, &used, &mut d);
        assert_eq!(result.relink.renamed(Res::Swatch, "SpotRed"), "SpotRed");
    }

    /// Add keeps names storable and avoids inks whose swatches were deleted.
    #[test]
    fn pasted_separated_images_choose_storable_unoccupied_names() {
        for name in ["SpotRed".to_string(), "S".repeat(MAX_NAME), format!("{}é", "é".repeat(126)), "界".repeat(MAX_NAME / 3)] {
            for conflict in [false, true] {
                let mut base = name.as_str();
                while base.len() + 2 > MAX_NAME {
                    base = &base[..base.char_indices().last().unwrap().0];
                }
                let occupied = format!("{base} 2");
                let unrelated = format!("{base} ?");
                let overflow = format!("{} {}", base.chars().take(3).collect::<String>(), "9".repeat(240));
                let plates = vec![
                    InkPlate { name: name.clone(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] },
                    InkPlate { name: occupied.clone(), cmyk: [1.0, 0.0, 0.0, 0.0], data: vec![64] },
                ];
                let separated = Separated::new(1, 1, plates).unwrap();
                let blob = vectorcraft_doc::ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
                let swatch = Swatch { name: name.clone(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true };
                let clip = Clipboard { images: BTreeMap::from([("ink".into(), blob.clone())]), swatches: vec![swatch.clone()], ..Default::default() };
                let mut used = Used::default();
                used.names.entry(Res::Image).or_default().insert("ink".into());
                used.names.entry(Res::Swatch).or_default().insert(name.clone());
                let mut d = Document::new(10.0, 10.0);
                if conflict {
                    d.swatches.push(Swatch { name: format!("{base} 3"), paint: Paint::solid(Color::BLACK), ..swatch.clone() });
                    d.swatches.push(Swatch { name: unrelated.clone(), ..swatch.clone() });
                    d.swatches.push(Swatch { name: overflow.clone(), ..swatch.clone() });
                    d.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..swatch });
                }
                let mut out = Imported::default();
                clip.import_swatches(&mut d, &used, &SwatchChoices::add_all(), false, &mut out, &mut None);
                clip.import_images(&mut d, &used, false, &mut out).unwrap();
                let pasted = d.images[&out.relink.renamed(Res::Image, "ink")].separated().unwrap();
                let ink = &pasted.plates[0];
                assert_eq!(ink.name != name, conflict);
                assert!(ink.name.len() <= MAX_NAME);
                assert_ne!(ink.name, occupied);
                assert_ne!(ink.name, unrelated, "a nonnumeric suffix is not a numbered copy");
                assert_ne!(ink.name, overflow, "an unrepresentable counter is not a generated copy");
                assert!(d.swatch(&ink.name).is_some_and(|w| w.paint == Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
                assert_eq!(ink.data, [128]);
                assert_eq!(pasted.plates[1], separated.plates[1]);
                assert_eq!(blob.separated().unwrap().plates[0].name, name);
                // Malformed numeric suffixes on otherwise tagged names stay unrelated.
                if conflict && name.len() > MAX_NAME - 2 {
                    let head = ink.name.rsplit_once(' ').unwrap().0;
                    let tag = head.rsplit_once('~').unwrap().1;
                    d.swatches.push(Swatch { name: format!("{head} ?"), ..clip.swatches[0].clone() });
                    d.swatches.push(Swatch { name: format!("~{tag} {}", "9".repeat(30)), ..clip.swatches[0].clone() });
                }
                // A repeated paste reuses the same shortened swatch and rewritten image.
                let (swatches, images) = (d.swatches.len(), d.images.len());
                let mut repeated = Imported::default();
                clip.import_swatches(&mut d, &used, &SwatchChoices::add_all(), false, &mut repeated, &mut None);
                clip.import_images(&mut d, &used, false, &mut repeated).unwrap();
                assert_eq!(repeated.relink.renamed(Res::Swatch, &name), ink.name);
                assert_eq!(d.swatches.len(), swatches);
                assert_eq!(d.images.len(), images);
            }
        }
    }

    /// A renamed plate that cannot round-trip must fail instead of silently losing its ink.
    #[test]
    fn pasted_separated_images_reject_unstorable_renames() {
        let name = "S".repeat(MAX_NAME);
        let separated = Separated::new(1, 1, vec![InkPlate { name: name.clone(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] }]).unwrap();
        let blob = vectorcraft_doc::ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
        let clip = Clipboard { images: BTreeMap::from([("ink".into(), blob.clone())]), ..Default::default() };
        let mut used = Used::default();
        used.names.entry(Res::Image).or_default().insert("ink".into());
        let mut out = Imported::default();
        out.relink.renames.entry(Res::Swatch).or_default().insert(name.clone(), format!("{name} 2"));
        let mut d = Document::new(10.0, 10.0);
        let error = clip.import_images(&mut d, &used, false, &mut out).unwrap_err();
        assert!(error.to_string().contains("plate names cannot be stored"), "{error}");
        assert!(d.images.is_empty());
        assert_eq!(blob.separated().unwrap().plates[0].name, name);
        let error = clip.import_images(&mut d, &used, true, &mut out).unwrap_err();
        assert!(error.to_string().contains("plate names cannot be stored"), "{error}");
        assert!(d.images.is_empty());
    }
    /// Renaming affects only the pasted plates; source samples and resolution survive.
    #[test]
    fn pasted_separated_images_relink_names_and_preserve_metadata() {
        let separated = Separated::new(1, 1, vec![InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] }]).unwrap();
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 0.5, 1.0));
        let files = [vectorcraft_doc::separated::PlateFile {
            name: "ink.plate".into(),
            size: 7,
            modified: 11,
            hash: Some(vectorcraft_doc::links::hash_bytes(b"inkdata")),
        }];
        let blob = vectorcraft_doc::ImageBlob::separated_tiff_clipped(&separated, Some((144.0, 288.0)), &files, Some(&path)).unwrap();
        let clip = Clipboard { images: BTreeMap::from([("ink".into(), blob.clone())]), ..Default::default() };
        let mut used = Used::default();
        used.names.entry(Res::Image).or_default().insert("ink".into());
        let mut out = Imported::default();
        out.relink.renames.entry(Res::Swatch).or_default().insert("SpotRed".into(), "SpotRed 2".into());
        let mut d = Document::new(10.0, 10.0);
        // A shared existing blob cannot be rewritten in place.
        d.images.insert("ink".into(), blob.clone());
        clip.import_images(&mut d, &used, true, &mut out).unwrap();
        let key = out.relink.renamed(Res::Image, "ink");
        let pasted = &d.images[&key];
        assert_eq!(pasted.spot_plates()[0].0, "SpotRed 2");
        assert_eq!(pasted.plate_files(), files);
        assert_eq!(pasted.separated_clip(), Some(path));
        assert_eq!(pasted.separated().unwrap().plates[0].data, separated.plates[0].data);
        assert_eq!(vectorcraft_doc::ppi::resolution(&pasted.bytes), vectorcraft_doc::ppi::resolution(&blob.bytes));
        assert_eq!(d.images["ink"], blob);
        assert_eq!(blob.spot_plates()[0].0, "SpotRed");
    }
    /// Damaged samples with readable plate headers must not be pasted under stale ink names.
    #[test]
    fn pasted_separated_images_report_unreadable_samples() {
        use std::io::Cursor;
        use tiff::{decoder::Decoder, tags::Tag};
        let separated = Separated::new(1, 1, vec![InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] }]).unwrap();
        let blob = vectorcraft_doc::ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
        let mut decoder = Decoder::new(Cursor::new(blob.bytes.as_slice())).unwrap();
        decoder.next_image().unwrap();
        let offset = decoder.get_tag_u64_vec(Tag::StripOffsets).unwrap()[0] as usize;
        let length = decoder.get_tag_u64_vec(Tag::StripByteCounts).unwrap()[0] as usize;
        let mut bytes = (*blob.bytes).clone();
        bytes[offset..offset + length].fill(0);
        let broken = vectorcraft_doc::ImageBlob::new("image/tiff", bytes);
        assert!(!broken.spot_plates().is_empty(), "readable ink header");
        assert!(broken.separated().is_none(), "damaged sample stream");
        let clip = Clipboard { images: BTreeMap::from([("ink".into(), broken)]), ..Default::default() };
        let mut used = Used::default();
        used.names.entry(Res::Image).or_default().insert("ink".into());
        let mut out = Imported::default();
        out.relink.renames.entry(Res::Swatch).or_default().insert("SpotRed".into(), "SpotRed 2".into());
        let mut d = Document::new(10.0, 10.0);
        let error = clip.import_images(&mut d, &used, false, &mut out).unwrap_err();
        assert!(error.to_string().contains("could not read image plates"), "{error}");
        assert!(d.images.is_empty());
    }
}
