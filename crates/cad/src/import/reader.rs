//! What the import uses of a drawing, from `craft_dxf::model`: header variables; the layer,
//! linetype and text style tables; the blocks; the entities; the layouts; the image files.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_dxf::model::{self, EntityRecord};
use vectorcraft_geom::Point;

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
    /// Binary region data from the drawing that owns these records, by local handle.
    pub regions: Rc<HashMap<u64, Vec<u8>>>,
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
    pub fn frame(&self) -> vectorcraft_geom::Affine {
        vectorcraft_geom::Affine::scale(self.scale) * vectorcraft_geom::Affine::translate(-self.base.to_vec2())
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
    /// The binary solid-modeler data of the regions, by handle (DXF 2013 and later keep it in
    /// the ACDSDATA section).
    pub regions: Rc<HashMap<u64, Vec<u8>>>,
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
        d.regions = Rc::new(region_data(&doc));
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
                regions: d.regions.clone(),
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
        let block = |name: &str| self.blocks.get(name).map(|b| b.records.clone()).unwrap_or_default();
        // The active paper layout keeps its art in the ENTITIES section, flagged paper space.
        let (block_name, paper) = match &layout.block {
            None => (MODEL_BLOCK, false),
            Some(b) if b == PAPER_BLOCK => (PAPER_BLOCK, true),
            Some(b) => return block(b),
        };
        let mut out: Vec<EntityRecord<'a>> = self.entities.iter().filter(|e| e.paper_space() == paper).cloned().collect();
        out.extend(block(block_name));
        out
    }

    /// The layer named `name` (any case).
    pub fn layer(&self, name: &str) -> Option<&LayerDef> {
        self.layer_index.get(&name.to_uppercase()).and_then(|i| self.layers.get(*i))
    }

    /// Make external reference `key` (a block's upper-case name) show `child`, the drawing it
    /// names, `scale` units of this drawing per unit of `child`. The block's art becomes `child`'s
    /// model space, and `child`'s layers, linetypes, text styles and blocks come in named
    /// `<block>|<name>`, as CAD apps name them (its layer 0 is this drawing's). Its linetypes are
    /// scaled by its `$LTSCALE` over this drawing's. `path` is the file `child` was read from: its
    /// images' relative paths are found from that file's folder.
    pub fn attach(&mut self, key: &str, mut child: Drawing<'a>, scale: f64, path: Option<&str>) {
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
        let records = child.layout(MODEL).map(|m| child.layout_records(m)).unwrap_or_default();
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
            b.regions = child.regions;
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

/// The binary data of each region in the ACDSDATA section: an `ACDSRECORD` names its entity's
/// handle (320), then holds the bytes (310 chunks) after `2 ASM_Data`, their count in 94.
fn region_data(doc: &model::Document<'_>) -> HashMap<u64, Vec<u8>> {
    let records = doc.entities.iter().chain(doc.blocks.iter().flat_map(|b| &b.entities));
    let wanted: HashSet<u64> = records.filter(|e| e.kind == "REGION").filter_map(|e| e.record().handle()).collect();
    let mut out = HashMap::new();
    if wanted.is_empty() {
        return out;
    }
    for section in doc.other_sections.iter().filter(|s| s.name.eq_ignore_ascii_case("ACDSDATA")) {
        for r in model::records(section.tags).into_iter().filter(|r| r.kind == "ACDSRECORD") {
            let Some(handle) = r.tags.iter().find(|t| t.code == 320).and_then(|t| model::parse_handle(&t.str())) else { continue };
            if !wanted.contains(&handle) || out.contains_key(&handle) {
                continue;
            }
            let Some(at) = r.tags.iter().position(|t| t.code == 2 && t.str_ref().is_some_and(|s| s.trim() == "ASM_Data")) else { continue };
            let data = r.tags.get(at + 1..).unwrap_or_default();
            let size = data.iter().find(|t| t.code == 94).and_then(|t| usize::try_from(t.i64()).ok());
            let mut bytes = Vec::new();
            let mut whole = true;
            for t in data.iter().filter(|t| t.code == 310) {
                whole = hex_bytes(t.str_ref().unwrap_or_default().trim(), &mut bytes);
                if !whole || bytes.len() > super::acis::MAX_BYTES {
                    break;
                }
            }
            if !whole {
                continue;
            }
            if let Some(bytes) = sized_region(bytes, size, super::acis::MAX_BYTES) {
                out.insert(handle, bytes);
            }
        }
    }
    out
}

/// A region's `bytes` cut to its declared `size`, or `None` when the record declares more bytes
/// than it holds (the data was cut short or damaged) or the data is longer than `limit`.
pub(super) fn sized_region(mut bytes: Vec<u8>, size: Option<usize>, limit: usize) -> Option<Vec<u8>> {
    match size {
        Some(n) if n <= bytes.len() => bytes.truncate(n),
        Some(_) => return None,
        None => {}
    }
    (bytes.len() <= limit).then_some(bytes)
}

/// Hex digits' bytes, two digits each, onto `out`. False when `hex` has a character that is not
/// a hex digit or an odd number of digits.
pub(super) fn hex_bytes(hex: &str, out: &mut Vec<u8>) -> bool {
    let digit = |c: u8| (c as char).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return false;
    }
    for pair in pairs {
        let (Some(hi), Some(lo)) = (digit(pair[0]), digit(pair[1])) else { return false };
        out.push(hi << 4 | lo);
    }
    true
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
