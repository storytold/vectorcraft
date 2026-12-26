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

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_brush::Brush;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::text::{KINSOKU_NAME_MAX, KINSOKU_SETS_MAX};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, CompositeFont, Document, Effect, GraphDesign, GraphicStyle, Kinsoku, KinsokuSet, Node, NodeKind,
    PatternDef, Symbol, SymbolExportType, SymbolNineSlice, SymbolRegistration, TextObject, TextStyleDef, comparable_art, name_template_sources,
    name_template_sources_in,
};

use super::super::brushsym::{set_natural_size, stored_natural_size};
use super::super::compositefonts::{CompositeImport, node_families, plan_import};
use super::super::inline::symbols_sized;
use super::super::textstyles::same_def;
use super::super::textwrap::AddedWrap;
use super::super::typecmd::{inline_sizes, refresh_bounds, refresh_bounds_but_inline, refresh_bounds_in, same_once_fitted, without_fit};

use super::super::patterncmds::add_pattern;
use super::super::{EngineError, Result, bad, unique_name};
use super::Clipboard;
use crate::session::{each_text_where, remeasure_tree};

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

/// Take the default family out of the type of `n` and its children (`out`), or put it back: type
/// that Paste without Formatting reset is set in the default family of the document it is pasted
/// into, whatever that name is where it was copied. The art of symbols, patterns and opacity masks
/// is not reset, and keeps its families.
fn swap_reset_family(n: &mut Node, out: bool) {
    let default = vectorcraft_doc::CharStyle::default().font_family;
    let (from, to) = if out { (default.as_str(), "") } else { ("", default.as_str()) };
    node_families(n, &mut |family| {
        if family == from {
            *family = to.to_string();
        }
    });
    for child in n.children_mut().into_iter().flatten() {
        swap_reset_family(Arc::make_mut(child), out);
    }
}

/// The attribute a character or paragraph style names its font family in.
const STYLE_FAMILY: &str = "font_family";

/// Every reference in the subtree of `n` (opacity-mask art included).
fn node_refs(n: &Node, f: Visit) {
    n.walk(&mut |m| {
        appearance_refs(&m.appearance, f);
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
                if let Some(ap) = &t.type_path_paint {
                    appearance_refs(ap, f);
                }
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
        appearance_filters(&m.appearance, out);
        if let NodeKind::Text(t) = &m.kind
            && let Some(ap) = &t.type_path_paint
        {
            appearance_filters(ap, out);
        }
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
        appearance_filter_names(&m.appearance, out);
        if let NodeKind::Text(t) = &m.kind
            && let Some(ap) = &t.type_path_paint
        {
            appearance_filter_names(ap, out);
        }
        if let Some(mask) = &m.extras().mask {
            node_filter_names(&mask.art, out);
        }
    });
}

/// A global or spot colour of its own (not a tint of another swatch): what colours link to.
fn is_base(w: &Swatch) -> bool {
    (w.global || w.spot) && matches!(w.paint, Paint::Solid { swatch: None, .. })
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
    symbols: OnceCell<NameIndex>,
    patterns: OnceCell<NameIndex>,
    styles: OnceCell<HashMap<u32, Vec<usize>>>,
    char_styles: OnceCell<NameIndex>,
    para_styles: OnceCell<NameIndex>,
    brushes: OnceCell<NameIndex>,
    graph_designs: OnceCell<NameIndex>,
}

/// The items of `list` named `name`, in order, `index` holding their positions (built from
/// `list` the first time).
fn named<'l, T>(index: &OnceCell<NameIndex>, list: &'l [T], name_of: impl Fn(&T) -> &str, name: &str) -> impl Iterator<Item = &'l T> {
    let index = index.get_or_init(|| {
        let mut by: NameIndex = HashMap::new();
        for (i, item) in list.iter().enumerate() {
            by.entry(name_of(item).to_string()).or_default().push(i);
        }
        by
    });
    let at: &[usize] = index.get(name).map_or(&[], Vec::as_slice);
    at.iter().filter_map(move |&i| list.get(i))
}

/// The brushes references lead to: a document's library, read the first time a brush is used
/// (`vectorcraft_brush::library` parses it), or the clipboard's own.
enum Brushes<'a> {
    Lazy(&'a Document, &'a OnceCell<Vec<Brush>>),
    Ready(&'a [Brush]),
}

impl<'a> Brushes<'a> {
    fn get(&self) -> &'a [Brush] {
        match *self {
            Brushes::Lazy(d, cell) => cell.get_or_init(|| vectorcraft_brush::library(d)),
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
            brushes: Brushes::Lazy(d, brushes),
            graph_designs: &d.graph_designs,
            placed: None,
            index: DefIndex::default(),
        }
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

/// The resources a set of objects uses, through the definitions they lead to.
#[derive(Default)]
pub(super) struct Used {
    names: BTreeMap<Res, BTreeSet<String>>,
    image_plates: BTreeSet<String>,
    mapped_images: BTreeMap<String, BTreeSet<PlateMapping>>,
    /// The tints (below 100 %) of the swatches used: (swatch, tint).
    tints: Vec<(String, f32)>,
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

impl Used {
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
            let mut found = |r: Ref<'_>| self.note(defs, r, &mut todo);
            match src {
                Source::Node(n) => node_refs(n, &mut found),
                Source::Placed(n) => node_refs(&n, &mut found),
                Source::Appearance(a) => appearance_refs(a, &mut found),
                Source::Attrs(a) => attrs_refs(a, &mut found),
                Source::Paint(p) => paint_refs(p, &mut found),
            }
        }
    }

    /// Note `r`; a definition seen for the first time joins `todo`.
    fn note<'a>(&mut self, defs: &Defs<'a>, r: Ref<'_>, todo: &mut Vec<Source<'a>>) {
        let (res, name) = match r {
            Ref::Style(id) => {
                if self.styles.insert(id) && id != 0 {
                    let index = defs.index.styles.get_or_init(|| {
                        let mut by: HashMap<u32, Vec<usize>> = HashMap::new();
                        for (i, g) in defs.styles.iter().enumerate() {
                            by.entry(g.id).or_default().push(i);
                        }
                        by
                    });
                    let at = index.get(&id).map_or(&[][..], Vec::as_slice);
                    todo.extend(at.iter().filter_map(|&i| defs.styles.get(i)).map(|g| Source::Appearance(&g.appearance)));
                }
                return;
            }
            Ref::Swatch(name, tint) => {
                if tint < 1.0 && !self.has_tint(name, tint) {
                    self.tints.push((name.to_string(), tint));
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
            Ref::Name(res, name) => (res, name),
        };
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
                        self.note(defs, Ref::Name(Res::Swatch, &ink), todo);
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
        self.tints.iter().any(|(n, t)| n == name && *t == tint)
    }
    /// Does the clipboard carry swatch `w`: a used global or spot colour or gradient swatch, or a
    /// tint swatch of a tint used? (Never the built-in Registration swatch.)
    fn carries(&self, w: &Swatch) -> bool {
        let named = is_base(w) || matches!(w.paint, Paint::Gradient(_));
        !w.is_reserved() && (named && self.has(Res::Swatch, &w.name) || w.tint_of().is_some_and(|(b, t)| self.has_tint(b, t)))
    }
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
    found.into_iter().find(|n| same(n)).map(|n| if n == name { Placed::Existing } else { Placed::Reused(n.to_string()) })
}

/// Find `item` in `list` ([`existing`], `same` comparing it under the entry's name) or add it
/// under a free name.
fn place<T: Named>(list: &mut Vec<T>, item: &T, same_doc: bool, same: impl Fn(&T, &T) -> bool) -> Placed {
    let same_as = |n: &str| {
        let mut c = item.clone();
        c.set_name(n.to_string());
        list.iter().find(|x| x.name() == n).is_some_and(|x| same(x, &c))
    };
    if let Some(p) = existing(item.name(), list.iter().map(Named::name), same_doc, same_as) {
        return p;
    }
    let name = unique_name(item.name(), |n| list.iter().any(|x| x.name() == n));
    let mut c = item.clone();
    c.set_name(name.clone());
    list.push(c);
    Placed::added(item.name(), name)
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

/// How pasted art is relinked to the document's resources.
#[derive(Clone, Debug, Default)]
struct Relink {
    renames: BTreeMap<Res, BTreeMap<String, String>>,
    plate_names: BTreeMap<String, BTreeMap<String, String>>,
    /// An SVG filter effect's `(name, xml)` on the clipboard → its `(name, xml)` in the document
    /// ([`Clipboard::filter_links`]).
    filters: BTreeMap<(String, String), (String, String)>,
    /// Graphic style id on the clipboard → its id in the document. Links to other ids are dropped.
    styles: BTreeMap<u32, u32>,
    /// Swatch (its name in the document) → the colour linked colours show at 100 %.
    colors: BTreeMap<String, Color>,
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
    /// Template Repeater source that draws the variant takes ([`name_template_sources`]). Once the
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
        p.map_links(&mut |c, link, tint| {
            if let Some(l) = link {
                self.name(Res::Swatch, l);
                if let Some(base) = self.colors.get(l.as_str()) {
                    *c = base.tinted(*tint);
                }
            }
            false
        });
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
        // document. Each name is looked up once, so renames that chain (A to B, B to C) do not
        // apply twice.
        let items = a.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
        for e in a.effects.iter_mut().chain(items) {
            let key = if vectorcraft_render::effects::takes_graphics(&e.id) {
                vectorcraft_render::effects::GRAPHICS
            } else if vectorcraft_render::effects::takes_map_art(&e.id) {
                vectorcraft_render::effects::MAP_ART
            } else {
                continue;
            };
            let list = e.params.get_mut(key).and_then(Value::as_array_mut);
            for g in list.into_iter().flatten() {
                if let Some(Value::String(s)) = g.get_mut("symbol") {
                    self.name(Res::Symbol, s);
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
    /// other darkness take the contrast a redraw sets there.
    fn node(&self, n: &mut Node) {
        if !self.template_names.is_empty() {
            name_template_sources(n, &|name| self.template_names.get(name).map(String::as_str));
        }
        let shades = crate::cmd::graph::wedge_shades(n);
        self.links(n);
        crate::cmd::graph::follow_wedge_shades(n, &shades, self.color_mode);
    }
    /// [`Self::node`] without the legend labels' contrast.
    fn links(&self, n: &mut Node) {
        self.appearance(&mut n.appearance);
        let mut reset = false;
        if !self.fonts.is_empty() {
            node_families(n, &mut |family| reset |= self.fonts.rename(family));
        }
        if !self.keep_styles {
            n.extras_mut().graphic_style = n.extras().graphic_style.and_then(|id| self.styles.get(&id).copied());
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            self.links(Arc::make_mut(&mut m.art));
        }
        if let Some(cm) = n.extras_if_any().and_then(|e| e.color_mask.as_deref_mut()) {
            self.name(Res::Image, &mut cm.key);
            self.name(Res::Image, &mut cm.from);
        }
        if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
            for s in &mut g.series_paints {
                s.fill.iter_mut().chain(s.stroke.iter_mut()).for_each(|p| self.paint(p));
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
            self.links(Arc::make_mut(c));
        }
    }
}

/// The characters and sequences of Kinsoku set `s`, without its name.
fn kinsoku_chars(s: &KinsokuSet) -> (&[char], &[char], &[char], &[String]) {
    (&s.cannot_start, &s.cannot_end, &s.hanging, &s.inseparable)
}

/// Is `ours` (a document definition's art) the art of `theirs` (a pasted one's) once that is
/// relinked by `r`, whatever ids the objects of each have ([`same_definition`])? Graphic style links
/// don't count: they are relinked last.
fn same_art(r: &Relink, ours: &[Arc<Node>], theirs: &[Arc<Node>]) -> bool {
    let relinked = |r: &Relink, art: &[Arc<Node>]| -> Vec<Arc<Node>> {
        art.iter()
            .map(|n| {
                let mut n = (**n).clone();
                r.node(&mut n);
                Arc::new(n)
            })
            .collect()
    };
    ours.len() == theirs.len() && same_definition(&relinked(&Relink::default(), ours), &relinked(r, theirs))
}

/// Art `art` of a definition of `d` with the names a paste into another document gives the sources of
/// its Template Repeaters ([`name_template_sources`]), to compare with copied art.
fn as_copied(d: &Document, art: &Arc<Node>) -> Arc<Node> {
    let mut art = art.clone();
    name_template_sources_in(&mut art, &|name| d.variant_base(name));
    art
}

/// [`as_copied`] of each object of `art`.
fn all_as_copied(d: &Document, art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    art.iter().map(|a| as_copied(d, a)).collect()
}

/// Brush `b` of `d` with its art [`as_copied`].
fn brush_as_copied(d: &Document, b: &Brush) -> Brush {
    let mut b = b.clone();
    b.art_mut().into_iter().for_each(|a| name_template_sources(a, &|name| d.variant_base(name)));
    b
}

/// Is `ours` (a document symbol's art) the art a paste gives symbol art `theirs`: `redrawn`
/// ([`Clipboard::redrawn_art`]) when the paste draws its graphs again, else `theirs` relinked by `r`
/// ([`same_art`])?
fn same_symbol_art(r: &Relink, ours: &Arc<Node>, theirs: &Arc<Node>, redrawn: Option<&Arc<Node>>) -> bool {
    match redrawn {
        Some(art) => same_definition(&[unstyled(ours)], std::slice::from_ref(art)),
        None => same_art(r, std::slice::from_ref(ours), std::slice::from_ref(theirs)),
    }
}

/// `art` without its graphic style links, which are relinked last.
fn unstyled(art: &Node) -> Arc<Node> {
    let mut n = art.clone();
    Relink::default().links(&mut n);
    Arc::new(n)
}

/// Are `a` and `b` the same art, whatever ids the objects of each have ([`comparable_art`])? A
/// document gives the art of its definitions new ids when it is opened with ids its other objects
/// hold, and when art is copied into it or drawn again. Type that was not laid out yet is compared
/// as laying it out leaves it too ([`same_once_fitted`]): a definition the document took in is laid
/// out, and the library's own is not.
pub(in crate::cmd) fn same_but_ids(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    let same = |a: &[Arc<Node>], b: &[Arc<Node>]| {
        let comparable = |art: &[Arc<Node>]| comparable_art(&Node::group(vectorcraft_doc::NodeId(0), art.to_vec()));
        comparable(a) == comparable(b)
    };
    a == b || (a.len() == b.len() && (same(a, b) || same_once_fitted(a, b, same)))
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
    for n in now.patterns.iter_mut().flat_map(|p| &mut p.art) {
        each_text_where(n, &mut lacks_size, &mut size);
        remeasure_tree(n);
    }
    AddedWrap::new().resolve_sized(&mut now, |d, art| d.patterns.iter_mut().flat_map(|p| p.art.iter_mut()).for_each(art));
    std::mem::take(&mut now.patterns[0].art)
}

/// Are `a` and `b`, the art of two definitions with wrap objects, the same by `same` once both are
/// wrapped in the current fonts ([`wrapped_now`])? Layout runs only if the art matches after
/// removing the text fit and wrap outlines. An inline graphic without a size takes the size of
/// one showing the same symbol in the other art.
pub(in crate::cmd) fn same_wrapped_now(a: &[Arc<Node>], b: &[Arc<Node>], same: impl Fn(&[Arc<Node>], &[Arc<Node>]) -> bool) -> bool {
    let has_wrap = |art: &[Arc<Node>]| {
        art.iter().any(|root| {
            let mut found = false;
            walk_with_masks(root, &mut |n| found |= n.extras().wrap.is_some());
            found
        })
    };
    if a.len() != b.len() || !has_wrap(a) || !has_wrap(b) {
        return false;
    }
    let unfitted = |art: &[Arc<Node>]| {
        let mut art = art.to_vec();
        for n in &mut art {
            each_text_where(n, &mut |_| true, &mut |t| {
                without_fit(t);
                for shape in &mut t.wrap {
                    shape.path = Default::default();
                    shape.member_ends.clear();
                }
            });
        }
        art
    };
    if !same(&unfitted(a), &unfitted(b)) {
        return false;
    }
    let sizes = inline_sizes(a, b);
    same(&wrapped_now(a, &sizes), &wrapped_now(b, &sizes))
}

/// [`same_but_ids`] for the art of definitions: art with wrap objects is also the same once both are
/// wrapped in the fonts now ([`same_wrapped_now`]).
pub(in crate::cmd) fn same_definition(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    same_but_ids(a, b) || same_wrapped_now(a, b, same_but_ids)
}

/// Is `ours` (a document brush) brush `theirs` (a pasted one) once the art of that is relinked by
/// `r`, whatever ids the objects of each have? Graphic style links don't count, as in
/// [`same_art`].
fn same_brush(r: &Relink, ours: &Brush, theirs: &Brush) -> bool {
    let relinked = |r: &Relink, b: &Brush| {
        let mut b = b.clone();
        b.art_mut().into_iter().for_each(|a| r.node(a));
        b
    };
    let comparable = |b: &Brush| {
        let mut b = b.clone();
        b.art_mut().into_iter().for_each(|a| *a = comparable_art(a));
        b
    };
    let (ours, theirs) = (relinked(&Relink::default(), ours), relinked(r, theirs));
    ours == theirs || comparable(&ours) == comparable(&theirs)
}

/// A symbol's Symbol Options, which its document keeps by symbol name: copied with the symbol and
/// given to it under the name pasting adds it as.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolOptions {
    /// Natural size `(w, h)` (`None`: the document records none).
    pub size: Option<(f64, f64)>,
    pub registration: SymbolRegistration,
    pub export_type: SymbolExportType,
    /// 9-slice guides (`None`: 9-slice scaling off).
    pub nine_slice: Option<SymbolNineSlice>,
    /// Align to Pixel Grid.
    pub pixel_aligned: bool,
}

impl SymbolOptions {
    /// The options `d` keeps for symbol `name`.
    pub(in crate::cmd) fn of(d: &Document, name: &str) -> Self {
        Self {
            size: stored_natural_size(d, name),
            registration: d.symbol_registration(name),
            export_type: d.symbol_export_type(name),
            nine_slice: d.symbol_nine_slice(name),
            pixel_aligned: d.symbol_pixel_aligned(name),
        }
    }

    /// Make them the options of `d`'s symbol `name`.
    pub(in crate::cmd) fn give(&self, d: &mut Document, name: &str) {
        set_natural_size(d, name, self.size);
        d.set_symbol_registration(name, self.registration);
        d.set_symbol_export_type(name, self.export_type);
        d.set_symbol_nine_slice(name, self.nine_slice);
        d.set_symbol_pixel_aligned(name, self.pixel_aligned);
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

    /// Call `f` with each named resource it uses, including those its graphs draw with.
    fn each_use(&self, resources: &Defs<'_>, f: &mut dyn FnMut(Res, &str)) {
        let mut g = |r: Ref<'_>| match r {
            Ref::Name(res, n) => f(res, n),
            Ref::PlacedBrush(_, n) => f(Res::Brush, n),
            _ => {}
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
        let drawn: BTreeSet<String> = match self {
            Def::Symbol(s, _) => crate::cmd::graph::drawn_designs(&s.art),
            Def::Pattern(p) => p.art.iter().flat_map(|a| crate::cmd::graph::drawn_designs(a)).collect(),
            Def::Style(..) | Def::Brush(_) => BTreeSet::new(),
        };
        if !drawn.is_empty() {
            let drawn: Vec<String> = drawn.into_iter().collect();
            for (res, names) in designs_used(resources, &drawn).names {
                for name in names {
                    f(res, &name);
                }
            }
        }
    }

    /// Is it the definition `d` has under `name` after relinking and redrawing its graphs?
    fn same_in(&self, d: &Document, brushes: &Brushes<'_>, name: &str, clipboard: &Clipboard, out: &Imported) -> bool {
        let r = &out.relink;
        match self {
            Def::Style(res, s) => {
                let theirs = if *res == Res::CharStyle { &d.char_styles } else { &d.para_styles };
                let mut s = (*s).clone();
                r.style(&mut s);
                theirs.iter().any(|x| x.name == name && same_def(*res == Res::ParaStyle, x, &s))
            }
            Def::Symbol(s, options) => d.symbols.iter().any(|x| {
                x.name == name && options.is_none_or(|o| SymbolOptions::of(d, name) == *o) && {
                    let ours = as_copied(d, &x.art);
                    let redrawn = clipboard.redrawn_art(d, &s.art, false, out, false);
                    same_symbol_art(r, &ours, &s.art, redrawn.as_ref())
                        || clipboard.redrawn_art(d, &s.art, false, out, true).is_some_and(|art| same_symbol_art(r, &ours, &s.art, Some(&art)))
                }
            }),
            Def::Pattern(p) => d.pattern(name).is_some_and(|x| clipboard.same_pattern(d, x, p, false, out)),
            Def::Brush(b) => brushes.get().iter().any(|x| x.name == name && same_brush(r, &brush_as_copied(d, x), b)),
        }
    }

    /// The names of its kind in `d` (`brushes`: its brush library) that are its name or a numbered
    /// copy of it.
    fn names_in(&self, d: &Document, brushes: &Brushes<'_>) -> Vec<String> {
        let (res, name) = self.key();
        let names: Vec<String> = match res {
            Res::CharStyle => d.char_styles.iter().map(|s| s.name.clone()).collect(),
            Res::ParaStyle => d.para_styles.iter().map(|s| s.name.clone()).collect(),
            Res::Symbol => d.symbols.iter().map(|s| s.name.clone()).collect(),
            Res::Brush => brushes.get().iter().map(|b| b.name.clone()).collect(),
            _ => d.patterns.iter().map(|p| p.name.clone()).collect(),
        };
        names.into_iter().filter(|n| copy_of(name, n)).collect()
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

/// The strongly connected components of the graph `uses` (each node's successors), each after
/// those it reaches: (nodes, in their order; true for a loop, two or more nodes or one that uses
/// itself).
fn components(uses: &[Vec<usize>]) -> Vec<(Vec<usize>, bool)> {
    // Tarjan's algorithm, with an explicit stack of calls.
    const NONE: usize = usize::MAX;
    let (mut index, mut low, mut on) = (vec![NONE; uses.len()], vec![0; uses.len()], vec![false; uses.len()]);
    let (mut stack, mut next, mut groups) = (vec![], 0, vec![]);
    for root in 0..uses.len() {
        if index[root] != NONE {
            continue;
        }
        let mut calls: Vec<(usize, usize)> = vec![(root, 0)];
        (index[root], low[root], on[root]) = (next, next, true);
        next += 1;
        stack.push(root);
        while let Some(&(v, k)) = calls.last() {
            if let Some(&w) = uses[v].get(k) {
                if let Some(top) = calls.last_mut() {
                    top.1 += 1;
                }
                if index[w] == NONE {
                    (index[w], low[w], on[w]) = (next, next, true);
                    next += 1;
                    stack.push(w);
                    calls.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            calls.pop();
            if let Some(&(u, _)) = calls.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == index[v] {
                let mut group = vec![];
                while let Some(w) = stack.pop() {
                    on[w] = false;
                    group.push(w);
                    if w == v {
                        break;
                    }
                }
                group.sort_unstable();
                let looped = group.len() > 1 || uses[v].contains(&v);
                groups.push((group, looped));
            }
        }
    }
    groups
}

/// The names in `d` that `looped` (a loop of definitions that use each other, [`loop_groups`])
/// all have at once, each the same after relinking with those names: each one's name or a
/// numbered copy of it. The names are picked one definition at a time, in order, and each
/// definition is compared as soon as the names of those it uses are picked, so a pick that does
/// not fit is dropped with every combination that follows from it; at most 65,536 comparisons are
/// made. `None` when no combination fits, or none was found within that many comparisons. The brush
/// library of `d` is read once, the first time a brush is compared.
fn names_of_loop(d: &Document, looped: &[Def<'_>], clipboard: &Clipboard, out: &Imported, resources: &Defs<'_>) -> Option<Vec<String>> {
    let library = OnceCell::new();
    let brushes = Brushes::Lazy(d, &library);
    let names: Vec<Vec<String>> = looped.iter().map(|def| def.names_in(d, &brushes)).collect();
    if names.is_empty() || names.iter().any(Vec::is_empty) {
        return None;
    }
    // The definitions compared once the name at each position is picked.
    let mut compare_at: Vec<Vec<usize>> = vec![vec![]; looped.len()];
    for (i, uses) in uses_of(looped, resources).iter().enumerate() {
        compare_at[uses.iter().copied().fold(i, usize::max)].push(i);
    }
    let mut guess = Imported { relink: out.relink.clone(), merged_swatches: out.merged_swatches.clone(), ..Imported::default() };
    let (mut pick, mut budget, mut k) = (vec![0usize; looped.len()], 1usize << 16, 0);
    loop {
        let (res, own) = looped[k].key();
        guess.relink.renames.entry(res).or_default().insert(own.to_string(), names[k][pick[k]].clone());
        let fits = compare_at[k].iter().all(|&i| {
            budget = budget.saturating_sub(1);
            looped[i].same_in(d, &brushes, &names[i][pick[i]], clipboard, &guess)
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
    /// [`Clipboard::unformatted`]: the objects' own type keeps the default family.
    unformatted: bool,
    /// Resources added to the document (renamed ones included).
    pub added: usize,
    /// Swatch conflicts resolved by merging.
    pub merged: usize,
    /// `{kind, from, to}` for every resource the pasted objects now know under another name: added
    /// renamed, or a copy added renamed by an earlier paste.
    pub renamed: Vec<Value>,
    /// File-font resources refused while binding pasted type, and Text Wrap shapes kept past the limit
    /// on that work.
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
    /// The names of the patterns added to the document.
    added_patterns: BTreeSet<String>,
    /// The names of the graph designs added to the document.
    pub added_designs: BTreeSet<String>,
    /// The global and spot colors that took the document's color (merged).
    merged_swatches: BTreeSet<String>,
    /// Whether a name [`SwatchChoices::reserving`] reserves changed the name a swatch or pattern
    /// came in under.
    pub reserved_named: bool,
}

/// Which graphs in the art of the added symbols [`Imported::lay_out`] draws again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SymbolGraphs {
    /// Those that draw with [`Imported::kept_designs`].
    Kept,
    /// Those that draw with [`Imported::added_designs`] too.
    Added,
    /// None: [`Imported::redraw_added_symbols`] draws them once the pasted objects are in the document.
    Later,
}

impl Imported {
    fn placed(&mut self, r: Res, from: &str, p: &Placed) {
        if matches!(p, Placed::Added | Placed::Renamed(_)) {
            self.added += 1;
        }
        if let Placed::Reused(to) | Placed::Renamed(to) = p {
            self.renamed.push(json!({"kind": r.id(), "from": from, "to": to}));
            self.relink.renames.entry(r).or_default().insert(from.to_string(), to.clone());
        }
    }
    /// Lay out the type that came without its layout in the art of the symbols, patterns and graph
    /// designs this import added to `d`, in the composite fonts `d` has. Art read from a file has
    /// no layouts, and until it has, an instance's box, a tile's art and an inline graphic are
    /// measured by an estimate. The art `d` had already is left as it is. In the art of symbols and
    /// patterns, type that shows symbols inline is laid out as the edit ends
    /// ([`refresh_bounds_but_inline`]). Redraw graphs that use only existing designs. Wrap symbols that
    /// added designs show before measuring those designs ([`symbols_sized`]). Then resolve wrap in the
    /// added designs using the same work limit. A design past the limit keeps its saved wrap shapes and
    /// its measured inline sizes. Record designs whose wrap changes in [`Self::kept_designs`]. Redraw
    /// the remaining graphs that use the kept designs, then finish wrapping added symbols and patterns.
    pub(crate) fn lay_out_added(&mut self, d: &mut Document, wrap: &mut AddedWrap) {
        self.lay_out(d, wrap, SymbolGraphs::Kept);
    }

    /// [`Self::lay_out_added`] for a paste whose objects are not in `d` yet: the graphs of the added
    /// symbols are left for [`Self::redraw_added_symbols`], which changes the pasted instances too. The
    /// type in the added tiles is then wrapped there, after that of the symbols.
    pub(crate) fn lay_out_before_objects(&mut self, d: &mut Document, wrap: &mut AddedWrap) {
        self.lay_out(d, wrap, SymbolGraphs::Later);
    }

    /// Draw the graphs in the added symbols again with the designs `d` kept, and wrap the type around
    /// them, then the type in the added tiles. `wrap` is the one [`Self::lay_out_before_objects`] took,
    /// which wrapped the tiles itself when no added symbol draws with those designs.
    pub(crate) fn redraw_added_symbols(&mut self, d: &mut Document, wrap: &mut AddedWrap) {
        let redrawn = self.symbols_drawn_with(d, &self.kept_designs);
        if redrawn.is_empty() {
            return;
        }
        crate::cmd::graph::redraw_symbols_with_designs(d, &redrawn, &self.kept_designs);
        wrap.resolve(d, |d, art| {
            d.symbols.iter_mut().filter(|s| redrawn.contains(&s.name)).for_each(|s| art(&mut s.art));
        });
        self.wrap_added_patterns(d, wrap);
        self.warn_kept_shapes(wrap);
    }

    /// The added symbols with a graph that draws with one of `designs`.
    fn symbols_drawn_with(&self, d: &Document, designs: &BTreeSet<String>) -> BTreeSet<String> {
        if designs.is_empty() {
            return BTreeSet::new();
        }
        let drawn = |s: &&Symbol| self.added_symbols.contains(&s.name) && !crate::cmd::graph::drawn_designs(&s.art).is_disjoint(designs);
        d.symbols.iter().filter(drawn).map(|s| s.name.clone()).collect()
    }

    /// Symbols shown by the added designs, directly or through other symbols.
    fn design_symbols(&self, d: &Document) -> BTreeSet<String> {
        let mut shown = BTreeSet::new();
        let mut pending = Vec::new();
        let mut collect = |art: &Node, pending: &mut Vec<String>| {
            node_refs(art, &mut |r| {
                if let Ref::Name(Res::Symbol, name) = r
                    && shown.insert(name.to_owned())
                {
                    pending.push(name.to_owned());
                }
            });
        };
        for design in d.graph_designs.iter().filter(|g| self.added_designs.contains(&g.name)) {
            collect(&design.art, &mut pending);
        }
        while let Some(name) = pending.pop() {
            if let Some(symbol) = d.symbols.iter().find(|s| s.name == name) {
                collect(&symbol.art, &mut pending);
            }
        }
        shown
    }

    /// Note once that `wrap` left type with its saved shapes.
    fn warn_kept_shapes(&mut self, wrap: &AddedWrap) {
        if let Some(warning) = wrap.warning
            && !self.warnings.iter().any(|w| w == warning)
        {
            log::warn!("{warning}");
            self.warnings.push(warning.into());
        }
    }

    /// [`Self::lay_out_added`], drawing `graphs` of the added symbols again.
    fn lay_out(&mut self, d: &mut Document, wrap: &mut AddedWrap, graphs: SymbolGraphs) {
        if self.added_symbols.is_empty() && self.added_patterns.is_empty() && self.added_designs.is_empty() {
            return;
        }
        let _fonts = (!d.composite_fonts.is_empty()).then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        refresh_bounds_but_inline(d, |d, lay| {
            d.symbols.iter_mut().filter(|s| self.added_symbols.contains(&s.name)).for_each(|s| lay(&mut s.art));
            d.patterns.iter_mut().filter(|p| self.added_patterns.contains(&p.name)).flat_map(|p| p.art.iter_mut()).for_each(lay);
        });
        // A graph that uses an added design needs that design's measured art.
        let wraps = |g: &&GraphDesign| {
            let mut found = false;
            walk_with_masks(&g.art, &mut |n| found |= n.extras().wrap.is_some());
            found
        };
        let mut names = self.kept_designs.clone();
        if graphs == SymbolGraphs::Added {
            names.extend(self.added_designs.iter().cloned());
        } else {
            names.extend(d.graph_designs.iter().filter(|g| self.added_designs.contains(&g.name)).filter(wraps).map(|g| g.name.clone()));
        }
        let mut later = self.symbols_drawn_with(d, &names);
        let mut early = BTreeSet::new();
        if graphs != SymbolGraphs::Later {
            let uses_added = self.symbols_drawn_with(d, &self.added_designs);
            early = later.difference(&uses_added).cloned().collect();
            // Redraw with kept designs now and finish with measured designs later.
            crate::cmd::graph::redraw_symbols_with_designs(d, &self.added_symbols, &self.kept_designs);
            later.retain(|name| !early.contains(name));
        }
        let shown = if later.is_empty() { BTreeSet::new() } else { self.design_symbols(d) };
        // Wrap symbols whose redraw is complete or whose size an added design needs.
        wrap.resolve(d, |d, art| {
            d.symbols
                .iter_mut()
                .filter(|s| self.added_symbols.contains(&s.name) && (!later.contains(&s.name) || shown.contains(&s.name)))
                .for_each(|s| art(&mut s.art));
        });
        let sized = (!self.added_designs.is_empty() && !self.added_symbols.is_empty()).then(|| symbols_sized(d));
        for i in 0..d.graph_designs.len() {
            if self.added_designs.contains(&d.graph_designs[i].name) {
                let mut art = Arc::clone(&d.graph_designs[i].art);
                refresh_bounds_in(sized.as_ref().unwrap_or(d), &mut art);
                d.graph_designs[i].art = art;
            }
        }
        let measured: Vec<Arc<Node>> = d.graph_designs.iter().map(|g| Arc::clone(&g.art)).collect();
        wrap.resolve(d, |d, art| {
            d.graph_designs.iter_mut().filter(|g| self.added_designs.contains(&g.name)).for_each(|g| art(&mut g.art));
        });
        let changed: BTreeSet<String> =
            d.graph_designs.iter().zip(&measured).filter(|(g, measured)| !Arc::ptr_eq(&g.art, measured)).map(|(g, _)| g.name.clone()).collect();
        self.kept_designs.extend(changed);
        let mut names = self.kept_designs.clone();
        if graphs == SymbolGraphs::Added {
            names.extend(self.added_designs.iter().cloned());
        }
        let mut redrawn = self.symbols_drawn_with(d, &names);
        redrawn.retain(|name| !early.contains(name));
        later.retain(|name| !shown.contains(name));
        // The tiles then wait too, so the wrap work goes to the symbols first.
        let symbols_wait = graphs == SymbolGraphs::Later && !redrawn.is_empty();
        if graphs == SymbolGraphs::Later {
            later.retain(|name| !redrawn.contains(name));
        } else {
            crate::cmd::graph::redraw_symbols_with_designs(d, &redrawn, &names);
            later.extend(redrawn);
        }
        wrap.resolve(d, |d, art| {
            d.symbols.iter_mut().filter(|s| later.contains(&s.name)).for_each(|s| art(&mut s.art));
        });
        self.redraw_added_patterns(d);
        if !symbols_wait {
            self.wrap_added_patterns(d, wrap);
        }
        self.warn_kept_shapes(wrap);
    }

    /// Wrap the type in the added tiles, once the type in the added symbols is wrapped.
    fn wrap_added_patterns(&self, d: &mut Document, wrap: &mut AddedWrap) {
        wrap.resolve(d, |d, art| {
            d.patterns.iter_mut().filter(|p| self.added_patterns.contains(&p.name)).flat_map(|p| p.art.iter_mut()).for_each(art);
        });
    }

    /// Redraw graphs in added tiles with the designs whose wrap or retained art changed.
    fn redraw_added_patterns(&self, d: &mut Document) {
        if self.kept_designs.is_empty() {
            return;
        }
        for i in 0..d.patterns.len() {
            if self.added_patterns.contains(&d.patterns[i].name) {
                let mut art = d.patterns[i].art.clone();
                for node in &mut art {
                    if !crate::cmd::graph::drawn_designs(node).is_disjoint(&self.kept_designs) {
                        crate::cmd::graph::redraw_detached(d, Arc::make_mut(node), &self.kept_designs);
                    }
                }
                if art != d.patterns[i].art {
                    d.patterns[i].art = art;
                }
            }
        }
    }

    /// Give the reply `out` of a command that adds resources from a library the warnings of the import.
    pub(crate) fn warn(warnings: &[String], out: &mut Value) {
        if !warnings.is_empty() {
            let warning = warnings.join("; ");
            out["warning"] = json!(match out["warning"].as_str() {
                Some(existing) => format!("{existing}; {warning}"),
                None => warning,
            });
        }
    }

    /// Point a pasted copy at the document's resources. A pie's legend labels in wedges that now show a color of the
    /// other darkness take the contrast a redraw sets there. Graph labels pasted without formatting take the default black
    /// or white of `d`'s color mode. Fonts the copy carries are bound to the faces `d` holds.
    pub(crate) fn apply(&mut self, n: &mut Node, d: &Document) {
        if self.relinks {
            if self.unformatted {
                swap_reset_family(n, true);
            }
            self.relink.node(n);
            if self.unformatted {
                swap_reset_family(n, false);
            }
        }
        if self.unformatted {
            crate::cmd::graph::plain_label_colors(n, d.color_mode);
        }
        for note in vectorcraft_text::FontDb::global().bind_node_file_fonts(n, &|key| d.images.get(key)) {
            if !self.warnings.contains(&note) {
                self.warnings.push(note);
            }
        }
    }
}

impl Clipboard {
    /// `nodes` (from `src`) and the resources of `src` they use.
    pub(crate) fn gather(src: &Document, nodes: Vec<Node>) -> Self {
        let library = OnceCell::new();
        let used = Used::of(&Defs::of(src, &library), &nodes);
        Self::with_used(src, &used, &library, nodes)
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
        (Self::with_used(src, &used, &library, nodes), art)
    }

    /// `nodes` and the resources of `src` that `used` names (`library`: the brush library of `src`,
    /// read when a brush was used).
    fn with_used(src: &Document, used: &Used, library: &OnceCell<Vec<Brush>>, nodes: Vec<Node>) -> Self {
        let pick = |r: Res, list: &[TextStyleDef]| list.iter().filter(|s| used.has(r, &s.name)).cloned().collect::<Vec<_>>();
        // Read when a brush was used.
        let brushes = match (used.names.get(&Res::Brush), library.get()) {
            (Some(names), Some(library)) => library.iter().filter(|b| names.contains(&b.name)).cloned().collect(),
            _ => vec![],
        };
        // Those the document can use, as its type draws in them.
        let usable = CompositeFont::usable(&src.composite_fonts);
        let fonts = usable.as_deref().unwrap_or(&src.composite_fonts);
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
        let mut normal_type = super::NormalType::of(src);
        let normal: Vec<_> = [&normal_type.char_style, &normal_type.para_style]
            .into_iter()
            .flatten()
            .flat_map(|s| [Source::Attrs(&s.attrs), Source::Attrs(&s.char_attrs)])
            .collect();
        if !normal.is_empty() {
            let mut under = Used::default();
            under.follow(&Defs::of(src, library), normal);
            normal_type.swatches = src.swatches_iter().filter(|w| under.carries(w) && !used.carries(w)).cloned().collect();
        }
        Self {
            composite_fonts: fonts.iter().filter(|f| used.families.contains(&f.name.to_lowercase())).cloned().collect(),
            images: src.images.iter().filter(|(k, _)| used.has(Res::Image, k)).map(|(k, b)| (k.clone(), b.clone())).collect(),
            symbols: src.symbols.iter().filter(|s| used.has(Res::Symbol, &s.name)).cloned().collect(),
            symbol_options: src
                .symbols
                .iter()
                .filter(|s| used.has(Res::Symbol, &s.name))
                .map(|s| (s.name.clone(), SymbolOptions::of(src, &s.name)))
                .collect(),
            symbol_variants: src.symbol_variants().into_iter().filter(|(name, _)| used.has(Res::Symbol, name)).collect(),
            patterns: src.patterns.iter().filter(|p| used.has(Res::Pattern, &p.name)).cloned().collect(),
            swatches: src.swatches_iter().filter(|w| used.carries(w)).cloned().collect(),
            graphic_styles: src.graphic_styles.iter().filter(|g| g.id != 0 && used.styles.contains(&g.id)).cloned().collect(),
            char_styles: pick(Res::CharStyle, &src.char_styles),
            para_styles: pick(Res::ParaStyle, &src.para_styles),
            normal_type,
            brushes,
            graph_designs: src.graph_designs.iter().filter(|g| used.has(Res::GraphDesign, &g.name)).cloned().collect(),
            set_densities: src.set_densities_of(&nodes),
            units: src.units,
            dont_fill_open_paths: src.setup.dont_fill_open_paths,
            text_threads: src.text_threads.iter().filter(|thread| thread.len() > 1 && thread.iter().all(|id| frames.contains(id))).cloned().collect(),
            nodes,
            ..Default::default()
        }
    }

    /// The resources the objects use now (Paste without Formatting leaves text styles behind),
    /// pasted into `d`: the art of a graph design `d` has under the same name is not followed, as
    /// `d` keeps its own design.
    pub(super) fn used(&self, d: &Document) -> Used {
        let designs: Vec<GraphDesign> = self.graph_designs.iter().filter(|g| !d.graph_designs.iter().any(|x| x.name == g.name)).cloned().collect();
        if !self.unformatted {
            return Used::of(&self.defs(&designs), &self.nodes);
        }
        let mut nodes = self.nodes.clone();
        nodes.iter_mut().for_each(|n| swap_reset_family(n, true));
        Used::of(&self.defs(&designs), &nodes)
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

    /// The used global and spot colours whose name `d` gives another one: (pasted, document).
    pub(super) fn conflicts<'a, 'd>(&'a self, d: &'d Document, used: &Used) -> Vec<(&'a Swatch, &'d Swatch)> {
        self.swatches
            .iter()
            .filter(|w| is_base(w) && used.has(Res::Swatch, &w.name))
            .filter_map(|w| d.swatch(&w.name).filter(|t| is_base(t) && (t.paint != w.paint || t.spot != w.spot)).map(|t| (w, t)))
            .collect()
    }

    /// Add the resources the objects use to `d` (inside the paste's undo step) and work out how
    /// pasted copies relink to them. Each style, symbol, pattern and brush is placed after those it
    /// uses, as [`import_text_styles`] places them, so that a style that paints with a pattern added
    /// under a free name ("Dots 2") is compared and added with that name. An error, with `d`
    /// unchanged, when a pasted SVG filter finds no free name ([`Self::filter_links`]).
    /// `same_doc`: `d` is the document the objects were copied from. With colors converted for the
    /// paste ([`Self::colors_converted`]), its color-bearing resources are compared as another
    /// document's are, while its image blobs are still the document's own under their keys. The type
    /// in the art added is laid out, and its graphs draw with the designs `d` keeps
    /// ([`Imported::lay_out_added`]).
    pub(crate) fn import_into(&self, d: &mut Document, choices: &SwatchChoices, same_doc: bool) -> Result<Imported> {
        let mut out = self.try_import_into(d, choices, same_doc)?;
        out.lay_out_added(d, &mut AddedWrap::new());
        Ok(out)
    }

    /// [`Self::import_into`] for a copy that shows what the import would do: the type in the art
    /// added is not laid out. A copy that is kept has [`Imported::lay_out_added`] called on it.
    pub(crate) fn try_import_into(&self, d: &mut Document, choices: &SwatchChoices, same_doc: bool) -> Result<Imported> {
        let used = self.used(d);
        self.import_used_with_images(d, &used, choices, same_doc && !self.colors_converted, same_doc)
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
        let colors: BTreeMap<String, Color> = self
            .conflicts(d, &used)
            .into_iter()
            .filter(|(w, _)| choices.of(&w.name) == SwatchChoice::Merge)
            .filter_map(|(w, _)| d.global_color(&w.name).map(|c| (w.name.clone(), c)))
            .collect();
        if colors.is_empty() {
            return;
        }
        let relink = Relink { colors, keep_styles: true, color_mode: d.color_mode, ..Default::default() };
        for n in &mut self.nodes {
            relink.node(n);
        }
    }

    /// [`Self::import_into`] for the resources `used` names. Each style, symbol, pattern and brush
    /// comes after the styles, symbols, patterns and brushes it uses ([`use_order`]), so that it is
    /// compared and relinked with their names here, and each loop of definitions that use each
    /// other is matched on its own ([`loop_groups`]). Pasted back into its own document
    /// (`same_doc`), each definition of a loop is the document's of its name.
    fn import_used(&self, d: &mut Document, used: &Used, choices: &SwatchChoices, same_doc: bool) -> Result<Imported> {
        let mut out = self.import_used_with_images(d, used, choices, same_doc, same_doc)?;
        out.lay_out_added(d, &mut AddedWrap::new());
        Ok(out)
    }

    /// [`Self::import_used`], with the image blobs matched as those of the document they came
    /// from when `same_doc_images`.
    fn import_used_with_images(
        &self,
        d: &mut Document,
        used: &Used,
        choices: &SwatchChoices,
        same_doc: bool,
        same_doc_images: bool,
    ) -> Result<Imported> {
        let mut out = Imported { unformatted: self.unformatted, ..Imported::default() };
        out.relink.color_mode = d.color_mode;
        out.relink.filters = self.filter_links(d, same_doc)?;
        out.relink.template_names = self.symbol_variants.iter().map(|(name, v)| (name.clone(), v.of.clone())).collect();
        let held = |name: &str| d.graph_designs.iter().any(|x| x.name == name);
        let new_designs = self.graph_designs.iter().filter(|g| used.has(Res::GraphDesign, &g.name) && !held(&g.name)).count();
        if new_designs > 0 && d.graph_designs.len().saturating_add(new_designs) > GraphDesign::MAX {
            return Err(EngineError::Other(format!("a document keeps at most {} graph designs", GraphDesign::MAX)));
        }
        if same_doc_images {
            self.restore_composite_fonts(d, used, same_doc, &mut out)?;
            out.relink.redefined = self.redefined_families(d, used);
        } else {
            self.import_composite_fonts(d, used, false, &mut out)?;
        }
        // Art that is measured or drawn again below is set in the composite fonts `d` has now.
        let _fonts = (!d.composite_fonts.is_empty()).then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        self.import_swatches(d, used, choices, same_doc, &mut out);
        self.import_images(d, used, same_doc_images, &mut out)?;
        self.import_kinsoku_sets(d, used, same_doc, &mut out);
        let mut defs: Vec<Def<'_>> = vec![];
        for (r, list) in [(Res::CharStyle, &self.char_styles), (Res::ParaStyle, &self.para_styles)] {
            defs.extend(list.iter().filter(|s| used.has(r, &s.name)).map(|s| Def::Style(r, s)));
        }
        defs.extend(self.symbols.iter().filter(|s| used.has(Res::Symbol, &s.name)).map(|s| Def::Symbol(s, self.symbol_options.get(&s.name))));
        defs.extend(self.patterns.iter().filter(|p| used.has(Res::Pattern, &p.name)).map(Def::Pattern));
        defs.extend(self.brushes.iter().filter(|b| used.has(Res::Brush, &b.name)).map(Def::Brush));
        // Groups to place in order; true for a loop of definitions that use each other.
        let resources = self.defs(&self.graph_designs);
        let (order, rest) = use_order(defs, &resources);
        let loops =
            loop_groups(&rest, &resources).into_iter().map(|(at, looped)| (at.into_iter().filter_map(|i| rest.get(i).copied()).collect(), looped));
        let groups: Vec<(Vec<Def<'_>>, bool)> = std::iter::once((order, false)).chain(loops).collect();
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
        // The document's brush library, read the first time a brush is placed. Each brush added goes
        // into the stored one too; nothing else in the loop changes it.
        let mut library: Option<Vec<Brush>> = None;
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
                match names_of_loop(d, group, self, &out, &resources) {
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
            if let Some(name) = matched.get(&(res, own.to_string())) {
                let p = if name == own { Placed::Existing } else { Placed::Reused(name.clone()) };
                out.placed(res, own, &p);
                continue;
            }
            match def {
                Def::Style(r, def) => {
                    let mut s = def.clone();
                    out.relink.style(&mut s);
                    let theirs = if r == Res::CharStyle { &mut d.char_styles } else { &mut d.para_styles };
                    let p = place(theirs, &s, same_doc, |a, b| !fresh && same_def(r == Res::ParaStyle, a, b));
                    if let Some(name) = p.new_name(&def.name) {
                        added_styles.push((r, name, def));
                    }
                    out.placed(r, &def.name, &p);
                }
                Def::Symbol(def, options) => {
                    let theirs: HashMap<String, SymbolOptions> = match options {
                        Some(_) => d
                            .symbols
                            .iter()
                            .filter(|s| copy_of(&def.name, &s.name))
                            .map(|s| (s.name.clone(), SymbolOptions::of(d, &s.name)))
                            .collect(),
                        None => HashMap::new(),
                    };
                    // A symbol whose graphs the paste draws again with the document's designs is the
                    // document's one that holds its art drawn that way (an earlier paste added it).
                    let compares = !fresh
                        && !(same_doc && d.symbols.iter().any(|s| s.name == def.name))
                        && d.symbols.iter().any(|s| copy_of(&def.name, &s.name));
                    let redrawn = compares.then(|| self.redrawn_art(d, &def.art, same_doc, &out, false)).flatten();
                    let ours: HashMap<String, Arc<Node>> =
                        d.symbols.iter().filter(|s| !fresh && copy_of(&def.name, &s.name)).map(|s| (s.name.clone(), as_copied(d, &s.art))).collect();
                    let r = &out.relink;
                    let names = || d.symbols.iter().map(|s| s.name.as_str());
                    let matches_art = |n: &str, redrawn: Option<&Arc<Node>>| {
                        !fresh
                            && options.is_none_or(|o| theirs.get(n) == Some(o))
                            && ours.get(n).is_some_and(|art| same_symbol_art(r, art, &def.art, redrawn))
                    };
                    // A copy whose graphs redraw for their wrap shapes can also match a held symbol.
                    let matched = existing(&def.name, names(), same_doc, |n| matches_art(n, redrawn.as_ref())).or_else(|| {
                        let art = compares.then(|| self.redrawn_art(d, &def.art, same_doc, &out, true)).flatten()?;
                        existing(&def.name, names(), same_doc, |n| matches_art(n, Some(&art)))
                    });
                    let p = matched.unwrap_or_else(|| place(&mut d.symbols, def, same_doc, |_, _| false));
                    if let Some(name) = p.new_name(&def.name) {
                        if let Some(o) = options {
                            o.give(d, &name);
                        }
                        // Its base symbol is this document's own, while the document still has it as a
                        // dynamic symbol with the replaced objects in their places. The replacements
                        // take the names their symbols, which are placed before it, have here.
                        let linked = self.symbol_variants.get(&def.name).filter(|_| same_doc).cloned().map(|mut v| {
                            v.swaps.iter_mut().for_each(|swap| swap.symbol = out.relink.renamed(Res::Symbol, &swap.symbol));
                            v
                        });
                        if let Some(v) = linked.filter(|v| d.variant_holds(&def.art, v)) {
                            d.set_symbol_variant(&name, Some(&v));
                        }
                        added_symbols.insert(name);
                    }
                    out.placed(Res::Symbol, &def.name, &p);
                }
                Def::Pattern(def) => {
                    let p = {
                        let matches = self.pattern_matcher(d, def, same_doc, &out);
                        let same = |n: &str| !fresh && d.pattern(n).is_some_and(&matches);
                        existing(&def.name, d.patterns.iter().map(|p| p.name.as_str()), same_doc, same)
                    }
                    .unwrap_or_else(|| {
                        // Its swatch comes along under the same name, which skips the reserved swatch
                        // names too, except its own name when that is reserved for a swatch of it.
                        let skipped = Cell::new(false);
                        let ours = |w: &Swatch| matches!(&w.paint, Paint::Pattern { pattern, .. } if *pattern == def.name);
                        let name = unique_name(&def.name, |n| {
                            let used = d.pattern(n).is_some() || d.swatch_name_taken(n);
                            let held = !used && choices.reserved.get(n).is_some_and(|w| n != def.name || !ours(w));
                            skipped.set(skipped.get() || held);
                            used || held
                        });
                        out.reserved_named |= skipped.get();
                        add_pattern(d, PatternDef { name: name.clone(), ..def.clone() });
                        // The name is left to a swatch it is reserved for that places the pattern
                        // otherwise; the swatch the pattern comes with gets another.
                        let placed = choices.reserved.get(&name).is_some_and(|w| ours(w) && w.paint != pattern_paint(&def.name));
                        if placed && d.swatches.last().is_some_and(|w| w.name == name) {
                            let other = unique_name(&name, |n| n == name || d.swatch_name_taken(n) || choices.reserved.contains_key(n));
                            if let Some(w) = d.swatches.last_mut() {
                                w.name = other;
                            }
                        }
                        // A pattern that comes in under another name than the one reserved for its
                        // swatch, because a pattern has that name, keeps that name for its swatch
                        // when no swatch or color group uses it.
                        let own = name != def.name
                            && !d.swatch_name_taken(&def.name)
                            && choices.reserved.get(&def.name).is_some_and(|w| w.paint == pattern_paint(&def.name));
                        if own && d.swatches.last().is_some_and(|w| w.name == name) {
                            if let Some(w) = d.swatches.last_mut() {
                                w.name = def.name.clone();
                            }
                            out.reserved_named = true;
                        }
                        Placed::added(&def.name, name)
                    });
                    added_patterns.extend(p.new_name(&def.name));
                    out.placed(Res::Pattern, &def.name, &p);
                }
                Def::Brush(b) => {
                    let lib = library.get_or_insert_with(|| vectorcraft_brush::library(d));
                    let r = &out.relink;
                    let p = place(lib, b, same_doc, |ours, theirs| !fresh && same_brush(r, &brush_as_copied(d, ours), theirs));
                    if let Some(name) = p.new_name(&b.name) {
                        // `place` put the brush at the end of `lib`.
                        vectorcraft_brush::append(d, lib.last().map_or(&[], std::slice::from_ref));
                        added_brushes.insert(name);
                    }
                    out.placed(Res::Brush, &b.name, &p);
                }
            }
        }
        // A source that draws a variant the document has linked to its symbol stays unnamed, so that
        // it follows the symbol's name.
        let mut names = std::mem::take(&mut out.relink.template_names);
        names.retain(|name, of| d.variant_base(&out.relink.renamed(Res::Symbol, name)) != Some(of.as_str()));
        out.relink.template_names = names;
        self.import_graphic_styles(d, used, same_doc, &mut out);
        self.import_graph_designs(d, used, same_doc, &mut out)?;
        for (r, name, def) in added_styles {
            let theirs = if r == Res::CharStyle { &mut d.char_styles } else { &mut d.para_styles };
            if let Some(s) = theirs.iter_mut().find(|s| s.name == name) {
                *s = TextStyleDef { name, ..def.clone() };
                out.relink.style(s);
            }
        }
        for s in d.symbols.iter_mut().filter(|s| added_symbols.contains(&s.name)) {
            out.relink.node(Arc::make_mut(&mut s.art));
        }
        out.added_symbols = added_symbols.into_iter().collect();
        for p in d.patterns.iter_mut().filter(|p| added_patterns.contains(&p.name)) {
            for a in &mut p.art {
                out.relink.node(Arc::make_mut(a));
            }
        }
        out.added_patterns = added_patterns.into_iter().collect();
        // Only the entries the paste added are written again.
        if !added_brushes.is_empty()
            && let Some(stored) = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut)
        {
            for raw in stored.iter_mut().filter(|raw| raw.get("name").and_then(Value::as_str).is_some_and(|name| added_brushes.contains(name))) {
                let Ok(mut b) = Brush::from_json(raw.clone()) else { continue };
                b.art_mut().into_iter().for_each(|a| out.relink.node(a));
                if let Ok(v) = serde_json::to_value(&b) {
                    *raw = v;
                }
            }
        }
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
        clip.graphic_styles.retain(|g| !d.graphic_styles.iter().any(|x| x.id == g.id));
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
        let mut nodes = |n: &Node| {
            // Opacity-mask art included.
            vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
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
        let mut taken: BTreeSet<String> = d.svg_filters.iter().map(|f| f.name.clone()).chain(found.iter().map(|(n, _)| n.clone())).collect();
        let mut effects_read = false;
        // The filter effects of the document, by name and definition.
        let mut held_effects = BTreeSet::new();
        let mut links = BTreeMap::new();
        for (name, xml) in found {
            let Some(held) = d.svg_filters.iter().find(|f| f.name == name).filter(|f| f.xml != xml.trim()) else { continue };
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
                    !d.svg_filters.iter().any(|f| &f.name == n)
                        && vectorcraft_render::effects::svg_filter::with_id(&xml, n).is_some_and(|drawn| drawn == *x)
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

    /// Image blobs: a different blob under a key the document uses gets a new key.
    fn import_images(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported) -> Result<()> {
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
            let blob = rewritten.as_ref().unwrap_or(original);
            let reuse_source = same_doc && rewritten.is_none();
            let final_mappings: Option<BTreeSet<_>> = used.mapped_images.get(key).map(|maps| {
                maps.iter()
                    .map(|(names, absent)| {
                        let mut names = names.clone();
                        out.relink.image_plate_names(key, &mut names, absent);
                        names
                    })
                    .collect()
            });
            let candidates =
                d.images.keys().filter(|k| final_mappings.as_ref().is_none_or(|maps| destination_mappings.get(k.as_str()) == Some(maps)));
            let found = existing(key, candidates.map(String::as_str), reuse_source, |k| d.images.get(k) == Some(blob));
            let p = found.unwrap_or_else(|| {
                let k = unique_name(key, |n| d.images.contains_key(n));
                d.images.insert(k.clone(), blob.clone());
                Placed::added(key, k)
            });
            out.placed(Res::Image, key, &p);
        }
        Ok(())
    }

    /// Global and spot colours (a name conflict merges or adds as `choices` say), then the tint
    /// swatches of the tints used and the gradient swatches.
    fn import_swatches(&self, d: &mut Document, used: &Used, choices: &SwatchChoices, same_doc: bool, out: &mut Imported) {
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
            stored.into_iter().flatten().map(|(name, _)| name).chain(linked).filter(|name| d.swatch(name).is_none()).collect()
        };
        let mut occupied = plate_names.clone();
        occupied.extend(orphaned.iter().cloned());
        for swatch in self.swatches.iter().filter(|w| used.carries(w)) {
            occupied.insert(swatch.name.clone());
        }
        let namespace = SwatchNames { plates: plate_names, occupied, orphaned };
        let conflicts: BTreeSet<String> =
            if same_doc { BTreeSet::new() } else { self.conflicts(d, used).into_iter().map(|(w, _)| w.name.clone()).collect() };
        let bases: Vec<&Swatch> = self.swatches.iter().filter(|w| is_base(w) && used.has(Res::Swatch, &w.name)).collect();
        for w in &bases {
            let p = if conflicts.contains(&w.name) && choices.of(&w.name) == SwatchChoice::Merge {
                out.merged += 1;
                out.merged_swatches.insert(w.name.clone());
                if namespace.plates.contains(&w.name) && d.swatch(&w.name).is_some_and(|existing| !existing.spot) {
                    out.warnings.push(format!("the image plate `{}` uses the document's process swatch for separations", w.name));
                }
                Placed::Existing
            } else {
                let (p, reserved_named) = add_swatch(d, w, w, same_doc, &choices.reserved, &out.relink, &namespace);
                out.reserved_named |= reserved_named;
                p
            };
            out.placed(Res::Swatch, &w.name, &p);
        }
        // Linked colours show the document's swatch of their link.
        for w in &bases {
            let name = out.relink.renamed(Res::Swatch, &w.name);
            if let Some(c) = d.global_color(&name) {
                out.relink.colors.insert(name, c);
            }
        }
        // Then the tint and gradient swatches, linked like the objects.
        for def in self.swatches.iter().filter(|w| !is_base(w) && used.carries(w)) {
            let mut w = def.clone();
            out.relink.paint(&mut w.paint);
            let (p, reserved_named) = add_swatch(d, &w, def, same_doc, &choices.reserved, &out.relink, &namespace);
            out.reserved_named |= reserved_named;
            out.placed(Res::Swatch, &def.name, &p);
        }
    }

    /// Graphic styles: in the source document by id, elsewhere by name and look.
    fn import_graphic_styles(&self, d: &mut Document, used: &Used, same_doc: bool, out: &mut Imported) {
        let mut index: Option<StyleIndex> = None;
        for g in self.graphic_styles.iter().filter(|g| used.styles.contains(&g.id)) {
            let index = index.get_or_insert_with(|| StyleIndex::of(&d.graphic_styles));
            let mut new = g.clone();
            out.relink.appearance(&mut new.appearance);
            let own = if same_doc { index.ids.get(&g.id).copied().or_else(|| index.first(&g.name)) } else { None };
            // Objects follow the style's id, not its name.
            let found = own.or_else(|| index.candidates(&g.name).find(|&i| d.graphic_styles.get(i).is_some_and(|x| x.same_look(&new))));
            let i = match found {
                Some(i) => i,
                None => {
                    let name = index.free_name(&g.name);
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
        let copied = as_copied(d, &ours.art);
        self.graph_designs.iter().find(|g| g.name == ours.name).is_none_or(|g| {
            if as_drawn && self.rewrapped_designs.contains(&g.name) {
                return true;
            }
            let mut art = Arc::clone(&g.art);
            name_template_sources_in(&mut art, &|name| self.symbol_variants.get(name).map(|v| v.of.as_str()));
            let (a, b) = (std::slice::from_ref(&art), std::slice::from_ref(&copied));
            let same = if as_drawn { same_but_ids(a, b) } else { same_definition(a, b) };
            !same
        }) || self.design_moved(&ours.name, same_doc, out)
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
                !self.design_differs(d, ours, same_doc, out, false)
                    || theirs().is_some_and(|theirs| same_art(&out.relink, &[as_copied(d, &ours.art)], std::slice::from_ref(&theirs.art)))
            })
        })
    }

    /// Compare candidates with one incoming tile, drawing each comparison form only once. A tile with the incoming art
    /// as it was copied is the same only when its graphs draw with the same designs here
    /// ([`Self::draws_alike`]).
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
            let bare = |p: &PatternDef| PatternDef { name: String::new(), art: vec![], ..p.clone() };
            if bare(ours) != bare(theirs) {
                return false;
            }
            let ours = all_as_copied(d, &ours.art);
            if same_art(&out.relink, &ours, &theirs.art) && *alike.get_or_init(|| self.draws_alike(d, &incoming, same_doc, out)) {
                return true;
            }
            let ours = Arc::new(Node::group(vectorcraft_doc::NodeId(0), ours));
            redrawn.iter().zip([false, true]).any(|(cached, as_drawn)| {
                cached
                    .get_or_init(|| self.redrawn_art(d, &incoming, same_doc, out, as_drawn))
                    .as_ref()
                    .is_some_and(|art| same_symbol_art(&out.relink, &ours, &incoming, Some(art)))
            })
        }
    }

    /// Symbol art `art` relinked as `out` has placed its resources, with its graphs drawn again with
    /// the designs of `d` that draw them otherwise ([`Self::design_differs`]), as a paste that adds
    /// the symbol draws it, to compare ([`same_symbol_art`]). `None` when no graph of it draws with
    /// such a design.
    fn redrawn_art(&self, d: &Document, art: &Arc<Node>, same_doc: bool, out: &Imported, as_drawn: bool) -> Option<Arc<Node>> {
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
        out.relink.node(Arc::make_mut(&mut art));
        // Comparing art must not consume document ids.
        let mut d = d.clone();
        // The paste lays out the type of the art it adds before it draws the graphs again, as
        // [`Imported::lay_out_added`] does, and a graph's plot can be placed by its labels' boxes.
        refresh_bounds_but_inline(&mut d, |_, lay| lay(&mut art));
        crate::cmd::graph::redraw_detached(&mut d, Arc::make_mut(&mut art), &differs);
        Some(unstyled(&art))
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
            out.relink.node(&mut art);
            let art = d.reid(&art);
            d.graph_designs.push(GraphDesign { name: g.name.clone(), art: Arc::new(art) });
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
    /// How many styles there are.
    len: usize,
    /// The first style of each name.
    names: HashMap<String, usize>,
    /// The styles named as a numbered copy ("Glow 2") of each name, in order.
    copies: HashMap<String, Vec<usize>>,
    /// The first style of each id but 0, which stands for none.
    ids: HashMap<u32, usize>,
    /// The highest id.
    top_id: u32,
    /// For each name numbered so far, the number its next copy is looked for from: names are only
    /// added, so the numbers below it stay taken.
    next: HashMap<String, usize>,
    /// How many names have been read or looked up.
    #[cfg(test)]
    reads: Cell<usize>,
}

impl StyleIndex {
    fn of(styles: &[GraphicStyle]) -> Self {
        let mut index = Self::default();
        for g in styles {
            index.push(&g.name, g.id);
        }
        index
    }

    /// Counts one name read or looked up, for the tests.
    fn count(&self) {
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
    }

    /// Note the style added after the others, named `name` with id `id`.
    fn push(&mut self, name: &str, id: u32) {
        self.count();
        let i = self.len;
        self.len += 1;
        self.number(i, id);
        // Only the first style of a name is found by it.
        if self.names.contains_key(name) {
            return;
        }
        self.names.insert(name.to_string(), i);
        if numbered_name(name)
            && let Some((base, _)) = name.rsplit_once(' ')
        {
            self.copies.entry(base.to_string()).or_default().push(i);
        }
    }

    /// Note that style `i` has id `id`.
    fn number(&mut self, i: usize, id: u32) {
        if id != 0 {
            self.ids.entry(id).or_insert(i);
            self.top_id = self.top_id.max(id);
        }
    }

    /// The first style named `name`.
    fn first(&self, name: &str) -> Option<usize> {
        self.count();
        self.names.get(name).copied()
    }

    /// The style named `name`, then its numbered copies, as [`existing`] tries them.
    fn candidates(&self, name: &str) -> impl Iterator<Item = usize> {
        self.first(name).into_iter().chain(self.copies.get(name).into_iter().flatten().copied())
    }

    /// The name [`unique_name`] gives a new style.
    fn free_name(&mut self, base: &str) -> String {
        if self.first(base).is_none() {
            return base.to_string();
        }
        let from = self.next.get(base).copied().unwrap_or(2);
        let free = (from..).map(|i| (i, format!("{base} {i}"))).find(|(_, n)| self.first(n).is_none());
        let Some((i, name)) = free else { return base.to_string() };
        self.next.insert(base.to_string(), i.saturating_add(1));
        name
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
    let used = Used::of_text_styles(&Defs::of(src, &library), chars, paras);
    let clip = Clipboard::with_used(src, &used, &library, vec![]);
    let before = [&d.char_styles, &d.para_styles].map(|l| l.iter().map(|s| s.name.clone()).collect::<BTreeSet<_>>());
    let out = clip.import_used(d, &used, &SwatchChoices::default(), false)?;
    let mut placed: Vec<LoadedStyle> = vec![];
    let mut seen: HashSet<(bool, String)> = HashSet::new();
    for (para, r, list) in [(false, Res::CharStyle, &clip.char_styles), (true, Res::ParaStyle, &clip.para_styles)] {
        for s in list {
            let name = out.relink.renamed(r, &s.name);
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
    let clip = Clipboard::with_used(src, &used, &library, vec![carrier]);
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
/// they paint with no pattern of `src`.
pub(crate) fn pattern_resources(src: &Document, attrs: &Map<String, Value>) -> Option<Document> {
    let paints = pattern_paints(attrs);
    let library = OnceCell::new();
    let mut used = Used::default();
    used.follow(&Defs::of(src, &library), vec![Source::Attrs(&paints)]);
    let clip = Clipboard::with_used(src, &used, &library, vec![]);
    (!clip.patterns.is_empty()).then(|| clip.to_document())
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
/// Graph Column and Graph Marker dialogs. `None` when `src` has no graph designs.
pub(crate) fn graph_design_library(src: &Document) -> Option<Document> {
    if src.graph_designs.is_empty() {
        return None;
    }
    let names: Vec<String> = src.graph_designs.iter().map(|g| g.name.clone()).collect();
    let library = OnceCell::new();
    let used = designs_used(&Defs::of(src, &library), &names);
    let clip = Clipboard::with_used(src, &used, &library, vec![]);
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
    Some(d)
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
    let clip = Clipboard::with_used(src, &used, &library, vec![]);
    let mut out = clip.import_used_with_images(d, &used, &SwatchChoices::default(), false, false)?;
    out.lay_out(d, &mut AddedWrap::new(), SymbolGraphs::Added);
    Ok(out)
}

/// Whether `name` ends in a space and a number, as a numbered copy's name ("Ink 2") does.
pub(crate) fn numbered_name(name: &str) -> bool {
    name.rsplit_once(' ').is_some_and(|(_, k)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
}

/// Incoming plate and swatch names stay available to their original owners.
struct SwatchNames {
    plates: BTreeSet<String>,
    occupied: BTreeSet<String>,
    orphaned: BTreeSet<String>,
}

/// Whether a name ends in the fingerprint syntax of a shortened swatch copy.
fn has_swatch_source_tag(name: &str) -> bool {
    name.rsplit_once('~').is_some_and(|(_, tag)| tag.len() == 64 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Old aliases reserved 21 bytes for numbering and could lose up to three more at a UTF-8 boundary.
fn could_be_legacy_plate_prefix(name: &str) -> bool {
    let limit = vectorcraft_doc::separated::MAX_NAME - 21;
    (limit - 3..=limit).contains(&name.len())
}

/// A numbered swatch copy, shortening only raster plate names at a UTF-8 boundary.
pub(in crate::cmd) fn numbered_swatch_name(base: &str, i: usize, plate: bool) -> String {
    let number = format!(" {i}");
    let source_tag = has_swatch_source_tag(base);
    let needs_shortening = base.len().saturating_add(number.len()) > vectorcraft_doc::separated::MAX_NAME;
    let suffix = if plate && (source_tag || needs_shortening || could_be_legacy_plate_prefix(base)) {
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(base.as_bytes());
        format!("~{digest:x}{number}")
    } else {
        number
    };
    let mut end = base.len();
    if plate {
        end = end.min(vectorcraft_doc::separated::MAX_NAME.saturating_sub(suffix.len()));
        while !base.is_char_boundary(end) {
            end -= 1;
        }
    }
    format!("{}{suffix}", &base[..end])
}

/// Whether a name is a numbered copy produced for a raster plate swatch.
pub(in crate::cmd) fn numbered_swatch_copy(base: &str, name: &str) -> bool {
    name.rsplit_once(' ').is_some_and(|(_, suffix)| suffix.parse::<usize>().is_ok_and(|i| i >= 2 && numbered_swatch_name(base, i, true) == name))
}

/// A plate copy with ambiguous provenance must carry the full source name's tag.
fn swatch_copy(base: &str, name: &str, plate: bool) -> bool {
    let tagged = name.rsplit_once(' ').is_some_and(|(head, _)| has_swatch_source_tag(head));
    if plate && name != base && (tagged || could_be_legacy_plate_prefix(base)) { numbered_swatch_copy(base, name) } else { copy_of(base, name) }
}

/// Swatch `w` in `d` ([`existing_matching`]), else added under a free name (swatches and colour groups
/// share one namespace) → where it went, and whether `reserved` changed its name. `source` is the
/// pasted swatch `w` stands for, before its links were relinked. A numbered name skips the names
/// in `reserved`. A numbered name in `reserved` ("Ink 2") that `d` does not use is kept for the
/// swatch it is reserved for: that swatch comes in under it, not as a numbered copy of it that `d`
/// has, and another swatch of that name gets a number. A numbered copy in `d` whose name is
/// reserved for another swatch, and that is that swatch with its links as `relink` gives them, is
/// left to it, whether or not the import brings that swatch.
fn add_swatch(
    d: &mut Document,
    w: &Swatch,
    source: &Swatch,
    same_doc: bool,
    reserved: &BTreeMap<String, Swatch>,
    relink: &Relink,
    namespace: &SwatchNames,
) -> (Placed, bool) {
    let plate = namespace.plates.contains(&w.name);
    let copy = |n: &str| swatch_copy(&w.name, n, plate);
    let permitted = |n: &str| n == w.name || (!namespace.occupied.contains(n) && (!plate || n.len() <= vectorcraft_doc::separated::MAX_NAME));
    let same = |n: &str| d.swatch(n).is_some_and(|t| *t == Swatch { name: n.to_string(), ..w.clone() });
    let kept = (!same_doc && numbered_name(&w.name) && !d.swatch_name_taken(&w.name)).then(|| reserved.get(&w.name)).flatten();
    let (owns, held) = (kept.is_some_and(|o| o == source), kept.is_some_and(|o| o != source));
    let is_owner = |t: &Swatch, o: &Swatch| {
        let mut o = o.clone();
        relink.paint(&mut o.paint);
        *t == o
    };
    let theirs = |n: &str| n != w.name && copy(n) && reserved.get(n).is_some_and(|o| o != source && d.swatch(n).is_some_and(|t| is_owner(t, o)));
    let names = || d.swatches_iter().map(|t| t.name.as_str());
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
    let name = if d.swatch_name_taken(&w.name) || held || (plate && namespace.orphaned.contains(&w.name)) {
        let mut free = |n: &String| {
            let taken = d.swatch_name_taken(n);
            skipped |= !taken && reserved.contains_key(n);
            !taken && !reserved.contains_key(n) && permitted(n)
        };
        (2..).map(|i| numbered_swatch_name(&w.name, i, plate)).find(&mut free).unwrap_or_else(|| d.free_swatch_name(&w.name))
    } else {
        w.name.clone()
    };
    d.swatches.push(Swatch { name: name.clone(), ..w.clone() });
    (Placed::added(&w.name, name), over_copy || skipped || passed_over)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        clip.import_graphic_styles(d, &used, same_doc, &mut out);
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
            let name = index.free_name("Glow");
            assert_eq!(name, numbered(i));
            index.push(&name, 0);
        }
        assert!(index.reads.get() <= 6 * N, "{} names read", index.reads.get());
    }

    /// The highest id there can be leaves the first free one below it.
    #[test]
    fn a_graphic_style_gets_a_free_id_when_the_highest_is_taken() {
        let mut d = Document::new(100.0, 100.0);
        d.graphic_styles = vec![style("Low", 1, 0.5), style("High", u32::MAX, 0.7)].into();
        assert_eq!(paste_styles(&mut d, vec![style("New", 7, 0.1)], false), [Some(2)]);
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
        clip.import_swatches(d, used, &SwatchChoices::add_all(), false, &mut out);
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
                clip.import_swatches(&mut d, &used, &SwatchChoices::add_all(), false, &mut out);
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
                clip.import_swatches(&mut d, &used, &SwatchChoices::add_all(), false, &mut repeated);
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
