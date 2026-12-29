//! What entities look up in the drawing they belong to: blocks, text styles and linetypes by handle,
//! dimension and multiline styles, attribute definitions, region data, the widths of leaders' texts,
//! how points are drawn, and which attributes show.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_dxf::Tag;
use craft_dxf::model::objects::MLineStyle;
use craft_dxf::model::{self, EntityRecord, Groups};
use craft_geom::Point;

use super::build::{family_of, text_width};
use super::entity::{Props, TextBack, TextItem, attribute_definition, attribute_lines, constant_attribute, mtext, text_in_range};
use super::reader::point;

/// The longest name a lookup keeps, in bytes: every entity using it copies it. CAD apps allow 255
/// characters.
const MAX_NAME: usize = 1024;
/// The most bytes of leaders' texts, formatting codes included, that are measured for want of a
/// stored width.
const MAX_MEASURED_BYTES: usize = if cfg!(test) { 4 << 10 } else { 1 << 20 };
/// The block that names no arrowhead.
pub(super) const NO_ARROW: &str = "_NONE";
/// The size of a point whose `$PDSIZE` is 0, in percent of the view's height.
const POINT_PERCENT: f64 = 5.0;

/// The lookups of one drawing.
#[derive(Debug, Default)]
pub(crate) struct Refs {
    /// The binary solid-modeler data of the regions, by handle (DXF 2013 and later keep it in
    /// the ACDSDATA section).
    pub regions: HashMap<u64, Vec<u8>>,
    pub points: PointStyle,
    pub attribute_display: AttributeDisplay,
    /// The upper-case names of the blocks the drawing defines, by the handle of their record.
    pub blocks: HashMap<u64, String>,
    /// The records of the blocks the drawing defines that `blocks` leaves out for a name longer than
    /// [`MAX_NAME`], by handle.
    pub long_blocks: HashSet<u64>,
    /// The upper-case names of the text styles, by handle.
    pub styles: HashMap<u64, String>,
    /// The upper-case names of the linetypes, by handle.
    pub linetypes: HashMap<u64, String>,
    /// The attribute definitions of the blocks, by handle.
    pub attributes: HashMap<u64, Attribute>,
    /// The constant attributes of each block with their tags, by the block's name (the names in
    /// upper case). A tag that another attribute, not constant, has too is left out: an insert's
    /// value for it can be that one's.
    pub constants: HashMap<String, HashSet<(String, Constant)>>,
    /// The dimension styles by upper-case name.
    dims: HashMap<String, Dim>,
    /// The multiline styles, their linetypes in upper case.
    mlines: Vec<MLineStyle>,
    mline_handles: HashMap<u64, usize>,
    mline_names: HashMap<String, usize>,
    /// The handles and upper-case names of the multiline styles left out for a linetype name longer
    /// than [`MAX_NAME`].
    long_mline_handles: HashSet<u64>,
    long_mline_names: HashSet<String>,
    /// The widths of the multiline texts of leaders that don't store them, by the text's handle.
    text_widths: HashMap<u64, TextWidth>,
    /// The layers of the multiline texts that leaders point to and that aren't invisible or blank,
    /// by the text's handle.
    leader_texts: HashMap<u64, String>,
}

/// The width of a multiline text, in drawing units.
#[derive(Debug)]
enum TextWidth {
    /// As the text stores it.
    Stored(f64),
    /// The text stores none: the one it comes in at, measured when a leader first needs it.
    /// `text` names its font family itself.
    Drawn { text: Box<TextItem>, width: OnceCell<f64> },
}

impl TextWidth {
    /// The width of MTEXT `e`: the one its lines take up (group 42), else the one it comes in at
    /// with the font families of `styles`. The column it is set in (41) says nothing about its
    /// lines, which come in unwrapped. `None` when the text shows nothing, holds a tab (whose width
    /// depends on the size the text is drawn at) or is longer than the `bytes` left to measure.
    fn read(e: &EntityRecord<'_>, styles: &HashMap<String, String>, bytes: &mut usize) -> Option<Self> {
        // An embedded object uses the same codes.
        let (own, _) = model::text::split_embedded(e.tags);
        if let Some(width) = stored_width(&Groups(own), 42) {
            return Some(Self::Stored(width));
        }
        // The contents as stored, codes included: text past the limit is not read at all.
        let chunks = own.iter().filter(|t| t.code == 3).chain(own.iter().find(|t| t.code == 1));
        let stored = chunks.filter_map(Tag::str_ref).map(str::len).sum();
        let left = bytes.checked_sub(stored)?;
        let mut text = mtext(&model::MText::read(e.tags), e.tags).filter(|t| !t.text.contains('\t'))?;
        *bytes = left;
        text.family = family_of(&text, styles).map(str::to_string);
        Some(Self::Drawn { text: Box::new(text), width: OnceCell::new() })
    }

    fn get(&self) -> f64 {
        match self {
            Self::Stored(width) => *width,
            Self::Drawn { text, width } => *width.get_or_init(|| text_width(text, text.family.as_deref())),
        }
    }
}

/// The width in group `code`: `None` when it is missing or 0, as where the file stores none.
pub(super) fn stored_width(g: &Groups<'_>, code: i32) -> Option<f64> {
    g.f(code).filter(|w| is_width(*w))
}

fn is_width(w: f64) -> bool {
    w > 0.0 && w.is_finite()
}

/// The widths of the texts that the leaders of `doc` point to and don't store the width of.
fn text_widths(doc: &model::Document<'_>, styles: &HashMap<String, String>) -> HashMap<u64, TextWidth> {
    let entities = || doc.entities.iter().chain(doc.blocks.iter().flat_map(|b| &b.entities));
    let wanted: HashSet<u64> =
        entities().filter(|e| e.kind == "LEADER" && stored_width(&e.groups(), 41).is_none()).filter_map(|e| e.groups().handle(340)).collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    let mut bytes = MAX_MEASURED_BYTES;
    entities()
        .filter(|e| e.kind == "MTEXT")
        .filter_map(|e| {
            let handle = e.record().handle().filter(|h| wanted.contains(h))?;
            Some((handle, TextWidth::read(e, styles, &mut bytes)?))
        })
        .collect()
}

/// The layers of the multiline texts that the leaders of `doc` point to and that aren't invisible or
/// blank, by the text's handle.
fn leader_texts(doc: &model::Document<'_>) -> HashMap<u64, String> {
    let entities = || doc.entities.iter().chain(doc.blocks.iter().flat_map(|b| &b.entities));
    let wanted: HashSet<u64> = entities().filter(|e| e.kind == "LEADER").filter_map(|e| e.groups().handle(340)).collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    entities()
        .filter(|e| e.kind == "MTEXT")
        .filter_map(|e| {
            let handle = e.record().handle().filter(|h| wanted.contains(h))?;
            let c = model::Common::read(e.tags);
            (c.visible && mtext(&model::MText::read(e.tags), e.tags).is_some()).then_some((handle, c.layer))
        })
        .collect()
}

/// How the drawing shows its points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PointStyle {
    /// `$PDMODE`: 0 a dot, 1 nothing, 2 a plus, 3 a cross, 4 a tick; 32 more with a circle, 64
    /// more with a square.
    pub mode: i64,
    /// The size in drawing units; `None` when it follows a view the file does not store.
    pub size: Option<f64>,
    /// The size follows the model space view.
    relative: bool,
}

impl PointStyle {
    /// Forgets a size that follows the model space view: a paper layout has a view of its own.
    pub fn leave_model_view(&mut self) {
        self.size = self.fixed();
    }

    /// The size where it is in units of the drawing: the only one that holds inside a block, which
    /// is placed at any scale.
    pub fn fixed(self) -> Option<f64> {
        self.size.filter(|_| !self.relative)
    }
}

/// Which attributes the drawing shows (`$ATTMODE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AttributeDisplay {
    /// 0: none.
    Off,
    /// 1, a value that is not listed or not a number, or no value: the ones that are not invisible.
    #[default]
    Normal,
    /// 2: the invisible ones too.
    All,
}

impl AttributeDisplay {
    fn read(doc: &model::Document<'_>) -> Self {
        // `Header::i` reads a damaged number as 0, which would hide every attribute.
        match doc.header.var("ATTMODE").and_then(|g| g.0.iter().find(|t| t.code == 70)?.checked_i64()) {
            Some(0) => Self::Off,
            Some(2) => Self::All,
            _ => Self::Normal,
        }
    }

    /// Whether an attribute with `flags` (group 70, bit 1: invisible) shows.
    pub fn shows(self, flags: i64) -> bool {
        match self {
            Self::Off => false,
            Self::Normal => flags & 1 == 0,
            Self::All => true,
        }
    }
}

/// What an attribute definition gives the inserts of its block.
#[derive(Clone, Debug)]
pub(crate) enum Attribute {
    /// It shows nothing.
    Hidden,
    /// It is constant: the block (upper case) shows its text, which can be blank.
    Constant(Rc<str>, Constant),
    /// Each insert has its own text.
    Value(Box<AttributeDef>),
}

/// The text of a constant attribute, and its layer and flags (group 70), which say whether its block
/// shows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Constant {
    pub layer: String,
    pub flags: i64,
    pub text: String,
    /// Whether it is multiline text, in which an insert's copy of it can have codes.
    pub multiline: bool,
}

/// An attribute definition of a block.
#[derive(Clone, Debug)]
pub(crate) struct AttributeDef {
    /// The block (upper case) and its base point.
    pub block: Rc<str>,
    pub base: Point,
    /// Group 70.
    pub flags: i64,
    pub props: Props,
    /// Where and how its text goes, in the block's coordinates; the text itself is empty.
    pub text: TextItem,
    /// The same when its text has several lines; the contents are empty.
    pub multiline: Option<model::MText>,
    /// What those lines have behind and around them.
    pub back: TextBack,
}

/// The dimension variables that leaders use.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Dim {
    /// `DIMASZ`: the arrowhead's length.
    pub arrow: Option<f64>,
    /// `DIMSCALE`: multiplies the other sizes.
    pub scale: Option<f64>,
    /// `DIMGAP`: the gap around the text; negative when a box is drawn around it at that gap.
    pub gap: Option<f64>,
    /// `DIMTAD`: where the text sits, 0 beside the line.
    pub position: Option<i64>,
    /// `DIMLDRBLK`: the arrowhead's block record.
    pub block: Option<u64>,
    /// `DIMCLRD` and `DIMLWD`: the line's color and lineweight.
    pub color: model::Color,
    pub lineweight: model::Lineweight,
    /// `DIMLTYPE`: the line's linetype record.
    pub linetype: Option<u64>,
}

impl Dim {
    /// The values of a style that sets nothing. Files leave out the variables that have them, in
    /// metric drawings too: metric styles store their own values.
    fn new() -> Self {
        Self {
            arrow: Some(0.18),
            scale: Some(1.0),
            gap: Some(0.09),
            position: Some(0),
            block: None,
            color: model::Color::ByBlock,
            lineweight: model::Lineweight::ByBlock,
            linetype: None,
        }
    }

    /// Set variable `name` to the value in `tag`.
    pub fn set(&mut self, name: &str, tag: &Tag) {
        match name {
            "DIMASZ" => self.arrow = Some(tag.f64()),
            "DIMSCALE" => self.scale = Some(tag.f64()),
            "DIMGAP" => self.gap = Some(tag.f64()),
            "DIMTAD" => self.position = Some(tag.i64()),
            "DIMLDRBLK" => self.block = model::parse_handle(&tag.str()).filter(|h| *h != 0),
            "DIMCLRD" => self.color = model::Color::from_index(tag.i64()),
            "DIMLWD" => self.lineweight = model::Lineweight::from_dxf(tag.i64()),
            "DIMLTYPE" => self.linetype = model::parse_handle(&tag.str()),
            _ => {}
        }
    }

    /// Size `v` times the overall scale (a scale of 0 follows the layout: taken as 1).
    pub fn scaled(&self, v: Option<f64>) -> f64 {
        v.unwrap_or(0.0) * self.scale.filter(|s| *s > 0.0).unwrap_or(1.0)
    }
}

/// `name` in upper case, unless it is too long to be one.
fn upper(name: &str) -> Option<String> {
    (name.len() <= MAX_NAME).then(|| name.to_uppercase())
}

impl Refs {
    /// The lookups of `doc`, whose text styles have the font families `styles` (by upper-case name).
    pub fn read(doc: &model::Document<'_>, styles: &HashMap<String, String>) -> Self {
        let mut refs = Refs {
            regions: craft_dxf::acis::binary_data(doc),
            points: points(doc),
            attribute_display: AttributeDisplay::read(doc),
            text_widths: text_widths(doc, styles),
            leader_texts: leader_texts(doc),
            ..Refs::default()
        };
        let defined: HashSet<String> = doc.blocks.iter().filter(|b| !b.name.is_empty()).filter_map(|b| upper(b.name)).collect();
        let long_defined: HashSet<String> = doc.blocks.iter().filter(|b| b.name.len() > MAX_NAME).map(|b| b.name.to_uppercase()).collect();
        for (handle, name) in doc.block_names() {
            let Some(name) = upper(name) else {
                if long_defined.contains(&name.to_uppercase()) {
                    refs.long_blocks.insert(handle);
                }
                continue;
            };
            // The block of the arrowhead "none" is empty: a file may name it without defining it.
            if name == NO_ARROW || defined.contains(&name) {
                refs.blocks.insert(handle, name);
            }
        }
        for style in doc.text_styles() {
            if let (Some(handle), Some(name)) = (style.handle, upper(&style.name)) {
                refs.styles.insert(handle, name);
            }
        }
        for linetype in doc.linetypes() {
            if let (Some(handle), Some(name)) = (linetype.handle, upper(&linetype.name)) {
                refs.linetypes.insert(handle, name);
            }
        }
        for style in doc.dim_styles() {
            let mut dim = Dim::new();
            for (name, tag) in &style.vars {
                dim.set(name, tag);
            }
            refs.dims.insert(style.name.to_uppercase(), dim);
        }
        for mut style in doc.objects_of("MLINESTYLE").filter_map(MLineStyle::read) {
            if style.elements.iter().any(|e| e.linetype.len() > MAX_NAME) {
                refs.long_mline_handles.extend(style.handle);
                refs.long_mline_names.extend(upper(&style.name));
                continue;
            }
            for e in &mut style.elements {
                e.linetype = e.linetype.trim().to_uppercase();
            }
            let at = refs.mlines.len();
            if let Some(handle) = style.handle {
                refs.mline_handles.insert(handle, at);
            }
            refs.mline_names.insert(style.name.to_uppercase(), at);
            refs.mlines.push(style);
        }
        for b in &doc.blocks {
            let name = upper(b.name).map(Rc::<str>::from);
            let mut constants = HashSet::new();
            let mut valued = HashSet::new();
            for e in b.entities.iter().filter(|e| e.kind == "ATTDEF") {
                let model::Attrib { tag, flags, .. } = model::Attrib::read("ATTDEF", e.tags);
                let tag = tag.to_uppercase();
                let place = e.record().handle().zip(name.clone());
                if flags & 2 != 0 {
                    // No insert has a text of its own for it, also when the block shows nothing: `None`
                    // for one that is invisible, without a height or out of range.
                    let text = constant_attribute(e).or_else(|| attribute_definition(e).map(|(_, blank)| (blank, false)));
                    let constant = text.filter(|(t, _)| text_in_range(t)).map(|(t, multiline)| {
                        let layer = model::Common::read(e.tags).layer;
                        Constant { layer, flags, text: t.text, multiline }
                    });
                    if let Some((handle, block)) = place {
                        refs.attributes.insert(handle, constant.clone().map_or(Attribute::Hidden, |c| Attribute::Constant(block, c)));
                    }
                    if let Some(constant) = constant.filter(|c| !c.text.is_empty()) {
                        constants.insert((tag, constant));
                    }
                    continue;
                }
                valued.insert(tag);
                let Some((handle, block)) = place else { continue };
                let multiline = attribute_lines(e).filter(|m| m.style.len() <= MAX_NAME);
                let def = attribute_definition(e)
                    .filter(|(props, text)| [&props.layer, &props.linetype, &text.style].iter().all(|s| s.len() <= MAX_NAME))
                    .map_or(Attribute::Hidden, |(props, text)| {
                        let back = if multiline.is_some() { TextBack::of_embedded(e.tags) } else { TextBack::default() };
                        Attribute::Value(Box::new(AttributeDef { block, base: point(b.base()), flags, props, text, multiline, back }))
                    });
                refs.attributes.insert(handle, def);
            }
            // An external reference shows the drawing it names or nothing, not a copy saved here.
            constants.retain(|(tag, _)| !b.is_xref() && !valued.contains(tag));
            // Of two blocks with one name the import keeps the last.
            refs.constants.insert(b.name.to_uppercase(), constants);
        }
        refs
    }

    /// The variables of dimension style `name` (any case), or of a style that sets nothing.
    pub fn dim(&self, name: &str) -> Dim {
        self.dims.get(&name.to_uppercase()).copied().unwrap_or_else(Dim::new)
    }

    /// The width of the multiline text `handle` that a leader without a width of its own points to;
    /// `None` when the drawing has no such text.
    pub fn text_width(&self, handle: u64) -> Option<f64> {
        self.text_widths.get(&handle).map(TextWidth::get).filter(|w| is_width(*w))
    }

    /// The layer of the multiline text `handle` that a leader points to; `None` when the drawing has
    /// no such text, or it is invisible or blank.
    pub fn leader_text_layer(&self, handle: u64) -> Option<&str> {
        self.leader_texts.get(&handle).map(String::as_str)
    }

    /// The style of a multiline: the one its handle names, else the one of its name.
    pub fn mline(&self, m: &model::MLine) -> Option<&MLineStyle> {
        let by_handle = m.style_handle.and_then(|h| self.mline_handles.get(&h));
        let at = by_handle.or_else(|| self.mline_names.get(&m.style.trim().to_uppercase()))?;
        self.mlines.get(*at)
    }

    /// Whether the drawing has the style of a multiline, left out for a linetype name that is too long.
    pub fn has_long_mline(&self, m: &model::MLine) -> bool {
        m.style_handle.is_some_and(|h| self.long_mline_handles.contains(&h)) || self.long_mline_names.contains(&m.style.trim().to_uppercase())
    }
}

/// How `doc` shows its points: a size of 0 or less is relative to the height of the view (the
/// active viewport's).
fn points(doc: &model::Document<'_>) -> PointStyle {
    let size = doc.header.f("PDSIZE").unwrap_or(0.0);
    let relative = size <= 0.0;
    let size = if size > 0.0 {
        Some(size)
    } else {
        let view = doc.vports().into_iter().find(|v| v.name.eq_ignore_ascii_case("*Active")).map(|v| v.height);
        let percent = if size < 0.0 { -size } else { POINT_PERCENT };
        view.map(|h| h * percent / 100.0)
    };
    let mode = doc.header.i("PDMODE").filter(|m| *m > 0).unwrap_or(0);
    PointStyle { mode, size: size.filter(|s| *s > 0.0 && s.is_finite()), relative }
}
