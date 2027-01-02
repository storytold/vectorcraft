//! What the import uses of a drawing, from `craft_dxf::model`: header variables; the layer,
//! linetype and text style tables; the blocks; the entities; the layouts; the image files.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_dxf::model::{self, EntityRecord};
use craft_geom::Point;

use super::entity::Referenced;
use super::parts::Parts;
use super::refs::Refs;

/// The first bytes of a binary DXF file (its format's signature).
pub const BINARY_SENTINEL: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\x00";

/// The header variables the import reads.
#[derive(Clone, Debug, Default)]
pub(crate) struct Header {
    /// `$ACADVER` (`AC1032`…).
    pub acadver: String,
    /// `$INSUNITS`: the drawing unit (0: unitless).
    pub insunits: i64,
    /// `$MEASUREMENT`: 0 imperial, 1 metric.
    pub measurement: Option<i64>,
    /// `$LTSCALE`: the global linetype scale.
    pub ltscale: f64,
    /// `$LWDEFAULT`: the default lineweight (hundredths of a millimetre).
    pub lwdefault: i32,
    /// `$INSBASE`: where the drawing sits when another drawing references it.
    pub insbase: Option<Point>,
}

/// A layer of the LAYER table.
#[derive(Clone, Debug)]
pub(crate) struct LayerDef {
    pub name: String,
    pub rgb: [u8; 3],
    /// Switched off (a negative colour) or frozen.
    pub hidden: bool,
    pub locked: bool,
    pub plot: bool,
    /// Its linetype (upper case).
    pub linetype: String,
    /// Hundredths of a millimetre; negative: the default.
    pub lineweight: i32,
}

/// A block definition.
#[derive(Clone, Debug)]
pub(crate) struct BlockDef<'a> {
    pub name: String,
    pub base: Point,
    pub records: Vec<EntityRecord<'a>>,
    /// For the art of a referenced drawing whose entities are not in memory: what gives those of its
    /// ENTITIES section, drawn before `records`.
    pub batches: Option<&'a Parts<'static>>,
    /// What these records look up in the drawing that owns them.
    pub refs: Rc<Refs>,
    /// A reference to another drawing whose art isn't in this file (not found, or not read).
    pub xref: bool,
    /// An external reference whose drawing was read: its art is that drawing's model space.
    pub attached: bool,
    /// An overlay: a reference that is not followed when the drawing holding it is itself referenced.
    pub overlay: bool,
    /// A saved block owned by an external reference.
    pub dependent: bool,
    /// The path of the drawing an external reference names, as stored.
    pub xref_path: Option<String>,
    /// For art read from a referenced drawing: the name its layers, linetypes, text styles and
    /// blocks take before `|` in this drawing.
    pub prefix: Option<String>,
    /// Drawing units of this drawing per unit of the block's art (a referenced drawing in another
    /// unit); 1 otherwise.
    pub scale: f64,
    /// For art read from a referenced drawing: that drawing's `$LWDEFAULT`, the lineweight its
    /// default-lineweight art draws at.
    pub lwdefault: Option<i32>,
    /// For art read from a referenced drawing: that drawing's image files. `None`: the imported
    /// drawing's own.
    pub images: Option<Rc<RefImages>>,
}

/// The image files of a referenced drawing, as it stores them, and the file it was read from,
/// which the paths of the images its art uses are resolved with ([`from_folder_of`]).
#[derive(Debug, Default)]
pub(crate) struct RefImages {
    pub drawing: Option<String>,
    /// By the handle of their IMAGEDEF.
    pub files: HashMap<u64, ImageFile>,
}

impl BlockDef<'_> {
    /// From the block's coordinates to its parent's, less its base point.
    pub fn frame(&self) -> craft_geom::Affine {
        craft_geom::Affine::scale(self.scale) * craft_geom::Affine::translate(-self.base.to_vec2())
    }
}

/// A raster image file that IMAGE entities show (an IMAGEDEF object).
#[derive(Clone, Debug)]
pub(crate) struct ImageFile {
    /// The file's path as the drawing stores it (absolute, or relative to the drawing).
    pub path: String,
    /// Its size in pixels (0 when not given).
    pub size: [f64; 2],
}

/// A layout: model space, or a paper layout with the block holding its art.
#[derive(Clone, Debug)]
pub(crate) struct LayoutDef {
    pub name: String,
    /// The block of a paper layout (upper case); `None` for model space.
    pub block: Option<String>,
}

/// The name of model space.
pub(crate) const MODEL: &str = "Model";
const MODEL_BLOCK: &str = "*MODEL_SPACE";
const PAPER_BLOCK: &str = "*PAPER_SPACE";

/// A drawing as the import reads it.
#[derive(Debug, Default)]
pub(crate) struct Drawing<'a> {
    pub header: Header,
    pub layers: Vec<LayerDef>,
    /// Index into `layers` by upper-case name.
    layer_index: HashMap<String, usize>,
    /// For each layer of a referenced drawing (upper-case name): the `$LWDEFAULT` of the drawing
    /// that owns it, nested references' layers included.
    layer_lwdefault: HashMap<String, i32>,
    /// Linetype patterns by upper-case name: dash (positive), gap (negative), dot (0) lengths.
    pub linetypes: HashMap<String, Vec<f64>>,
    /// The font family of each text style (upper-case name; empty: a CAD font).
    pub styles: HashMap<String, String>,
    /// Blocks by upper-case name.
    pub blocks: HashMap<String, BlockDef<'a>>,
    /// The ENTITIES section.
    pub entities: Vec<EntityRecord<'a>>,
    /// Model space first, then the paper layouts in tab order.
    pub layouts: Vec<LayoutDef>,
    /// The image files by the handle of their IMAGEDEF.
    pub images: HashMap<u64, ImageFile>,
    /// How many sections the file has (none: not a drawing).
    pub sections: usize,
    /// What its entities look up.
    pub refs: Rc<Refs>,
}

/// The colour of index `i` on paper: index 7 (white on a CAD screen) is black.
pub(crate) fn aci_paper(i: u8) -> [u8; 3] {
    if i == 7 { [0; 3] } else { model::aci::rgb(i) }
}

impl<'a> Drawing<'a> {
    /// What the import uses of `doc`.
    pub fn read(doc: model::Document<'a>) -> Self {
        let h = &doc.header;
        let header = Header {
            acadver: h.acadver().unwrap_or_default(),
            insunits: h.insunits(),
            measurement: h.measurement(),
            ltscale: h.ltscale(),
            lwdefault: i32::from(h.lwdefault()),
            insbase: h.point("INSBASE").map(point),
        };
        let mut d = Drawing { header, sections: doc.sections, ..Drawing::default() };
        for l in doc.layers() {
            d.layer_index.entry(l.name.to_uppercase()).or_insert(d.layers.len());
            d.layers.push(layer(l));
        }
        for lt in doc.linetypes() {
            d.linetypes.insert(lt.name.to_uppercase(), lt.pattern.iter().map(|e| e.length).collect());
        }
        for st in doc.text_styles().into_iter().filter(|s| !s.name.is_empty()) {
            d.styles.insert(st.name.to_uppercase(), st.family().unwrap_or_default());
        }
        let block_names = doc.block_names();
        d.layouts = layouts(&doc, &block_names);
        for def in doc.objects_of("IMAGEDEF").map(model::objects::ImageDef::read) {
            if let Some(h) = def.handle {
                d.images.entry(h).or_insert(ImageFile { path: def.file, size: def.size });
            }
        }
        d.refs = Rc::new(Refs::read(&doc, &d.styles));
        for b in doc.blocks {
            if b.name.is_empty() {
                continue;
            }
            let def = BlockDef {
                name: b.name.to_string(),
                base: point(b.base()),
                xref: b.is_xref(),
                attached: false,
                overlay: b.flags() & 8 != 0,
                dependent: b.flags() & 16 != 0,
                xref_path: b.xref_path().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()),
                prefix: None,
                scale: 1.0,
                lwdefault: None,
                images: None,
                records: b.entities,
                batches: None,
                refs: d.refs.clone(),
            };
            d.blocks.insert(b.name.to_uppercase(), def);
        }
        d.entities = doc.entities;
        d
    }

    /// The layout named `name` (any case; `model` is model space).
    pub fn layout(&self, name: &str) -> Option<&LayoutDef> {
        self.layouts.iter().find(|l| l.name.eq_ignore_ascii_case(name.trim()))
    }

    /// The entity records of `layout`.
    pub fn layout_records(&self, layout: &LayoutDef) -> Vec<EntityRecord<'a>> {
        let (paper, block) = self.layout_art(layout);
        let mut out = paper.map(|paper| records_in(&self.entities, paper)).unwrap_or_default();
        out.extend(block);
        out
    }

    /// Where the art of `layout` is: whether the records of the ENTITIES section it draws are those in
    /// paper space ([`records_in`]; `None`: it draws none), and the records of its block, drawn after them.
    pub fn layout_art(&self, layout: &LayoutDef) -> (Option<bool>, Vec<EntityRecord<'a>>) {
        // The active paper layout keeps its art in the ENTITIES section, flagged paper space.
        let (block, paper) = match layout.block.as_deref() {
            None => (MODEL_BLOCK, Some(false)),
            Some(PAPER_BLOCK) => (PAPER_BLOCK, Some(true)),
            Some(block) => (block, None),
        };
        (paper, self.blocks.get(block).map(|b| b.records.clone()).unwrap_or_default())
    }

    /// The layer named `name` (any case).
    pub fn layer(&self, name: &str) -> Option<&LayerDef> {
        self.layer_index.get(&name.to_uppercase()).and_then(|i| self.layers.get(*i))
    }

    /// Whether the lines that take their looks from layer `name` are drawn at the default lineweight
    /// of the drawing that owns the layer, without dashes.
    pub fn has_plain_lines(&self, name: &str) -> bool {
        self.layer(name).is_none_or(|l| {
            let default = self.layer_lwdefault.get(&name.to_uppercase()).copied().unwrap_or(self.header.lwdefault);
            (l.lineweight < 0 || l.lineweight == default) && l.linetype == "CONTINUOUS"
        })
    }

    /// The upper-case names of the layers that are off or frozen, as [`Self::layer`] finds them.
    pub fn hidden_layers(&self) -> HashSet<String> {
        self.layer_index.keys().filter(|name| self.layer(name).is_some_and(|l| l.hidden)).cloned().collect()
    }

    /// The blocks read from the drawings this one references, by upper-case name.
    pub fn referenced_blocks(&self) -> HashMap<String, Referenced> {
        let referenced = |b: &BlockDef<'_>| Some(Referenced { prefix: format!("{}|", b.prefix.as_ref()?), refs: b.refs.clone() });
        self.blocks.iter().filter_map(|(name, b)| Some((name.clone(), referenced(b)?))).collect()
    }

    /// Make external reference `key` (a block's upper-case name) show `child`, the drawing it
    /// names, `scale` units of this drawing per unit of `child`. The block's art becomes `child`'s
    /// model space, and `child`'s layers, linetypes, text styles and blocks come in named
    /// `<block>|<name>`, as CAD apps name them (its layer 0 is this drawing's). Its linetypes are
    /// scaled by its `$LTSCALE` over this drawing's. `path` is the file `child` was read from: its
    /// images' relative paths are found from that file's folder. `batches` gives the entities of a
    /// `child` that doesn't have them in memory.
    pub fn attach(&mut self, key: &str, mut child: Drawing<'a>, scale: f64, (path, batches): (Option<&str>, Option<&'a Parts<'static>>)) {
        let Some(name) = self.blocks.get(key).map(|b| b.name.clone()) else { return };
        let upper = name.to_uppercase();
        let lt = |t: &str| if is_keyword_linetype(t) { t.to_string() } else { format!("{upper}|{t}") };
        // `child`'s default lineweight stays its own art's.
        let lwdefault = child.header.lwdefault;
        for l in &child.layers {
            if l.name == "0" {
                continue;
            }
            let renamed = format!("{name}|{}", l.name);
            // A layer of a drawing `child` references keeps that drawing's default.
            let owner = child.layer_lwdefault.get(&l.name.to_uppercase()).copied().unwrap_or(lwdefault);
            let lineweight = if l.lineweight < 0 { owner } else { l.lineweight };
            self.layer_lwdefault.insert(renamed.to_uppercase(), owner);
            match self.layer_index.get(&renamed.to_uppercase()).copied() {
                // A copy this drawing saved keeps its settings, but its art's default is the
                // default of the drawing that owns the layer.
                Some(i) => {
                    if let Some(saved) = self.layers.get_mut(i).filter(|s| s.lineweight < 0) {
                        saved.lineweight = owner;
                    }
                }
                None => {
                    self.layer_index.insert(renamed.to_uppercase(), self.layers.len());
                    self.layers.push(LayerDef { name: renamed, linetype: lt(&l.linetype), lineweight, ..l.clone() });
                }
            }
        }
        // Dashes are drawn at this drawing's `$LTSCALE`: `child`'s keep the length its own gives them.
        let (own, host) = (child.header.ltscale, self.header.ltscale);
        let ltscale = if own.is_finite() && host.is_finite() && own > 0.0 && host > 0.0 { own / host } else { 1.0 };
        for (k, pattern) in &child.linetypes {
            self.linetypes.insert(lt(k), pattern.iter().map(|v| v * ltscale).collect());
        }
        for (k, family) in &child.styles {
            self.styles.insert(format!("{upper}|{k}"), family.clone());
        }
        // Without its entities in memory, those it has are only what the import looks up among them.
        let records = |m| if batches.is_some() { child.layout_art(m).1 } else { child.layout_records(m) };
        let records = child.layout(MODEL).map(records).unwrap_or_default();
        let base = child.header.insbase;
        // Resolved only for the images its art uses, when its blocks are read.
        let images = Rc::new(RefImages { drawing: path.map(str::to_string), files: std::mem::take(&mut child.images) });
        for (k, mut b) in child.blocks {
            let own = block_name(&k);
            if own.starts_with(MODEL_BLOCK) || own.starts_with(PAPER_BLOCK) {
                continue;
            }
            b.prefix = Some(b.prefix.map_or_else(|| name.clone(), |p| format!("{name}|{p}")));
            b.name = format!("{name}|{}", b.name);
            b.lwdefault = b.lwdefault.or(Some(lwdefault));
            // A block of a drawing `child` references keeps that drawing's images.
            b.images = b.images.or_else(|| Some(images.clone()));
            // The drawing read wins over a copy of its block the host saved, which can be older.
            self.blocks.insert(format!("{upper}|{k}"), b);
        }
        if let Some(b) = self.blocks.get_mut(key) {
            b.records = records;
            b.batches = batches;
            b.refs = child.refs;
            b.xref = false;
            b.attached = true;
            b.prefix = Some(name);
            b.scale = scale;
            b.lwdefault = Some(lwdefault);
            b.images = Some(images);
            // The base point is in `child`'s units: this drawing's base point, measured in them.
            b.base = base.unwrap_or(Point::new(b.base.x / scale, b.base.y / scale));
        }
    }
}

/// `stored`, a path or `file:` URL a referenced drawing stores, resolved with the file that drawing
/// was read from, `drawing`, as its document ([`craft_docpath::resolve`]): a relative path from its
/// folder, a root- or drive-relative one on its drive. A path that rule refuses resolves to no
/// path (the image names no file), not to one the imported drawing's folder would find. An empty
/// path and any path of a drawing without a file keep `stored`.
pub(super) fn from_folder_of(drawing: Option<&str>, stored: &str) -> String {
    let Some(drawing) = drawing.filter(|_| !stored.is_empty()) else { return stored.to_string() };
    craft_docpath::resolve(stored, Some(std::path::Path::new(drawing))).map_or_else(|_| String::new(), |p| p.to_string_lossy().into_owned())
}

/// The block's own name after any reference prefixes.
pub(crate) fn block_name(name: &str) -> &str {
    name.rsplit('|').next().unwrap_or(name)
}

/// `BYLAYER`, `BYBLOCK` and `CONTINUOUS`, which name no linetype of the table.
pub(crate) fn is_keyword_linetype(name: &str) -> bool {
    ["BYLAYER", "BYBLOCK", "CONTINUOUS"].iter().any(|k| k.eq_ignore_ascii_case(name))
}

pub(crate) fn point(p: model::Point) -> Point {
    Point::new(p[0], p[1])
}

fn layer(l: model::Layer) -> LayerDef {
    let rgb = match l.color {
        model::Color::Rgb(rgb) => rgb,
        model::Color::Index(i) => aci_paper(i),
        model::Color::ByLayer | model::Color::ByBlock => aci_paper(7),
    };
    LayerDef {
        // CAD apps never plot this layer of dimension points.
        plot: l.plot && !l.name.eq_ignore_ascii_case("Defpoints"),
        rgb,
        hidden: !l.on || l.frozen,
        locked: l.locked,
        linetype: l.linetype.to_uppercase(),
        lineweight: i32::try_from(l.lineweight.to_dxf()).unwrap_or(-3),
        name: l.name,
    }
}

/// The most bytes of layout and block names the layouts keep together. Each layout keeps its own
/// copy of its block's name, so many layouts naming one long block name multiplied it; real
/// drawings have a few dozen layouts with short names.
const MAX_LAYOUT_NAME_BYTES: usize = 4 << 20;

#[cfg(test)]
thread_local! {
    /// How many times [`layouts`] compared two layout names on this thread (tests).
    pub(crate) static LAYOUT_NAME_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A paper layout's name as [`layouts`] de-duplicates it (lower case: names differing only in
/// ASCII case are one layout).
struct LayoutKey(String);

impl PartialEq for LayoutKey {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(test)]
        LAYOUT_NAME_COMPARISONS.with(|n| n.set(n.get().saturating_add(1)));
        self.0 == other.0
    }
}

impl Eq for LayoutKey {}

impl std::hash::Hash for LayoutKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// The records of `entities` in paper space, or in model space.
pub(super) fn records_in<'a>(entities: &[EntityRecord<'a>], paper: bool) -> Vec<EntityRecord<'a>> {
    entities.iter().filter(|e| e.paper_space() == paper).cloned().collect()
}

/// Whether `doc` has a paper layout. One without layout objects has one when an entity is in paper
/// space.
pub(super) fn has_paper_layout(doc: &model::Document<'_>) -> bool {
    layouts(doc, &doc.block_names()).len() > 1
}

/// Model space, then each paper layout (its LAYOUT object, in tab order); a file without layout
/// objects but with paper-space art has one paper layout.
fn layouts(doc: &model::Document<'_>, block_names: &HashMap<u64, &str>) -> Vec<LayoutDef> {
    let mut paper: Vec<(i64, LayoutDef)> = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut name_bytes = 0usize;
    for l in doc.layouts() {
        let block = l.block_record.and_then(|h| block_names.get(&h)).map(|n| n.to_uppercase());
        if l.name.eq_ignore_ascii_case(MODEL) || block.as_deref() == Some(MODEL_BLOCK) {
            continue;
        }
        let Some(block) = block else { continue };
        let key = LayoutKey(l.name.to_ascii_lowercase());
        let cost = l.name.len() + block.len();
        // A layout past the allowance is skipped alone: a later short one is still offered, and a
        // skipped one reserves neither its name nor its bytes.
        if seen.contains(&key) || name_bytes.saturating_add(cost) > MAX_LAYOUT_NAME_BYTES {
            continue;
        }
        seen.insert(key);
        name_bytes += cost;
        paper.push((l.tab_order, LayoutDef { name: l.name, block: Some(block) }));
    }
    paper.sort_by_key(|(order, _)| *order);
    if paper.is_empty() && doc.entities.iter().any(EntityRecord::paper_space) {
        paper.push((1, LayoutDef { name: "Layout1".into(), block: Some(PAPER_BLOCK.into()) }));
    }
    std::iter::once(LayoutDef { name: MODEL.into(), block: None }).chain(paper.into_iter().map(|(_, l)| l)).collect()
}
