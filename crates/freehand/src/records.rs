//! One record per entry in the record list. Sizes follow the FreeHand 9 layout unless a version
//! delta says otherwise. A name this module does not know cannot be skipped safely, so parsing
//! stops.

use std::rc::Rc;

use crate::Error;
use crate::arrow::ArrowRec;
use crate::container::Limits;
use crate::cursor::{Cur, Piece, mul_size};
use crate::mac;
use crate::room::Room;

/// `m11, m12, m13, m21, m22, m23` with `x' = m11·x + m12·y + m13`.
pub(crate) type Matrix = [f64; 6];

pub(crate) const IDENTITY: Matrix = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

#[derive(Debug, Clone)]
pub(crate) struct Node3 {
    pub a: [f64; 2],
    pub cin: [f64; 2],
    pub cout: [f64; 2],
}

#[derive(Debug, Clone)]
pub(crate) struct Prop {
    pub kind: u16,
    pub id: u16,
    pub num: u32,
}

#[derive(Debug)]
pub(crate) enum ColorRec {
    Rgb(f64, f64, f64),
    /// Older `TintColor` stored as a fraction of `base` toward white (`tint` on a 0..65536 scale).
    Tint {
        base: u32,
        tint: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GradNote {
    None,
    Tapered,
    Cone,
    Contour,
}

#[derive(Debug)]
pub(crate) enum FillRec {
    Solid(u32),
    /// A PostScript fill, kept as the solid colour it names.
    PostScript(u32),
    Linear {
        c1: u32,
        c2: u32,
        angle: f64,
        stops: u32,
        note: GradNote,
    },
    Radial {
        c1: u32,
        c2: u32,
        cx: f64,
        cy: f64,
        stops: u32,
        note: GradNote,
    },
    Lens {
        color: u32,
        value: f64,
        mode: u8,
    },
    Pattern(u32),
    Tile(TileRec),
    Custom {
        color: u32,
        width: Option<f64>,
    },
}

/// A fill that repeats the art of a group.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TileRec {
    pub xform: u32,
    /// The group that holds the art of one tile.
    pub art: u32,
    /// Whether one of the two numbers whose meaning is not known differs from 0.
    pub unknown: bool,
    /// Across and up.
    pub scale: [f64; 2],
    /// Across and up, in points.
    pub offset: [f64; 2],
    /// Degrees counterclockwise.
    pub turn: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct StrokeRec {
    pub color: u32,
    pub dashes: u32,
    pub width: f64,
    /// The arrowhead art at the path's first point and at its last. 0 is none.
    pub arrows: [u32; 2],
    /// A pattern stroke, drawn as this solid colour.
    pub patterned: bool,
    /// A PostScript stroke, drawn as this solid colour.
    pub postscript: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum ShapeRec {
    Rect { style: u32, xform: u32, b: [f64; 4], rx: f64, ry: f64 },
    Oval { style: u32, xform: u32, b: [f64; 4], arc: Option<(f64, f64, bool)> },
    Poly { style: u32, xform: u32, n: u16, even_odd: bool, cx: f64, cy: f64, r1: f64, r2: f64, a1: f64, a2: f64 },
}

#[derive(Debug, Clone)]
pub(crate) struct TextRec {
    pub xform: u32,
    pub text: u32,
    pub attrs: u32,
    pub props: Vec<Prop>,
}

#[derive(Debug)]
pub(crate) struct ParaRec {
    pub block: u32,
    /// (start index into the block, character-style id).
    pub runs: Vec<(u16, u32)>,
}

/// One line of the layout FreeHand stored for a text, in the space of the text's box.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LineRec {
    /// The left end of the baseline, with y up, and the width of the line.
    pub place: [f64; 3],
    /// The first UTF-16 unit of the line, and how many it has with the end of the paragraph.
    pub start: u16,
    pub len: u16,
}

/// A placed image. `data` names the list that holds the image file, and is 0 when the drawing
/// only links to it. `link` then names the [`Rec::LinkedFile`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageRec {
    pub style: u32,
    pub data: u32,
    pub link: u32,
    pub xform: u32,
    /// Left, bottom, width and height before `xform`, in y-up points.
    pub b: [f64; 4],
    /// The Transparent setting: the white of a black-and-white or gray picture is see-through.
    pub transparent: bool,
}

/// Art drawn in perspective. `art` is the object as it was drawn before.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PerspectiveRec {
    pub style: u32,
    pub art: u32,
    /// Where the corners of the art's box go: lower left, lower right, upper right and upper left,
    /// in y-up points. `None` when the record names a node it does not have.
    pub corners: Option<[[f64; 2]; 4]>,
    /// The outline is those four corners with straight sides between them.
    pub plain: bool,
}

#[derive(Debug)]
pub(crate) enum Rec {
    None,
    Str(String),
    List {
        ids: Vec<u32>,
    },
    Pairs {
        parent: u32,
        pairs: Vec<(u32, u32)>,
    },
    Graphic {
        parent: u32,
        attrs: u32,
        pairs: Vec<(u32, u32)>,
    },
    Holder {
        parent: u32,
        value: u32,
    },
    FilterStyle {
        style: u32,
    },
    Block {
        layers: u32,
    },
    Layer {
        elements: u32,
        name: u32,
        visibility: u16,
    },
    /// `clip` is a `ClipGroup`: the same on-disk layout as `Group`.
    Group {
        style: u32,
        elements: u32,
        xform: u32,
        clip: bool,
    },
    Composite {
        style: u32,
        elements: u32,
    },
    Path {
        style: u32,
        closed: bool,
        even_odd: bool,
        nodes: Vec<Node3>,
    },
    Shape(ShapeRec),
    Xform(Matrix),
    Fill(FillRec),
    Stroke(StrokeRec),
    Arrow(ArrowRec),
    Dashes(Vec<f64>),
    Color(ColorRec),
    Stops(Vec<(u32, f64)>),
    Props(Vec<Prop>),
    SymbolClass {
        group: u32,
    },
    SymbolInstance {
        class: u32,
        matrix: Matrix,
    },
    /// `steps` is how many steps lie evenly between the objects, or `None` when that is not known.
    Blend {
        lists: [u32; 3],
        steps: Option<u32>,
    },
    Text(TextRec),
    Story {
        paras: Vec<u32>,
    },
    Paragraph(ParaRec),
    /// The stored layout of a text that has one line.
    OnlyLine(LineRec),
    Image(ImageRec),
    Perspective(PerspectiveRec),
    /// A placed Flash movie.
    Movie,
    /// One piece of an embedded file.
    Data(Piece),
    /// The pieces of one embedded file, in order.
    DataList(Vec<u32>),
    /// A file outside the drawing. `name` is the id of its file name. `path` is its full path, when
    /// that is plain ASCII: the record stores it in a code page it does not name.
    LinkedFile {
        name: u32,
        path: Option<String>,
    },
}

pub(crate) struct RawFile {
    pub version: u16,
    pub recs: Vec<Rec>,
    pub names: Vec<Rc<str>>,
    pub block_id: u32,
    pub props_id: u32,
    pub fallback: Option<(f64, f64)>,
}

impl RawFile {
    pub(crate) fn get(&self, id: u32) -> Option<&Rec> {
        if id == 0 { None } else { self.recs.get(usize::try_from(id.saturating_sub(1)).ok()?) }
    }

    pub(crate) fn name(&self, id: u32) -> &str {
        if id == 0 {
            return "";
        }
        self.names.get(usize::try_from(id.saturating_sub(1)).unwrap_or(usize::MAX)).map(AsRef::as_ref).unwrap_or("")
    }
}

struct Ctx<'a, 'b> {
    c: &'a mut Cur<'b>,
    version: u16,
    limits: &'a Limits,
    nodes: usize,
    /// Nodes of arrowhead art, which do not count in `nodes`: past the limit the art is skipped, and the
    /// drawing still opens.
    arrow_nodes: usize,
    items: usize,
}

pub(crate) fn parse(c: &mut Cur<'_>, types: &[Rc<str>], version: u16, limits: &Limits, mut room: Room) -> Result<Vec<Rec>, Error> {
    c.set_max_id(types.len());
    let mut ctx = Ctx { c, version, limits, nodes: 0, arrow_nodes: 0, items: 0 };
    room.take_all::<Rec>(types.len())?;
    let mut recs = Vec::new();
    recs.try_reserve_exact(types.len()).map_err(|_| crate::no_memory())?;
    for name in types {
        let (nodes, items) = (ctx.nodes + ctx.arrow_nodes, ctx.items);
        let rec = read_one(&mut ctx, name)?;
        // One record has at most 65,535 nodes and entries and one string, a few megabytes, so it is
        // charged once it is read.
        room.take_all::<Node3>(ctx.nodes + ctx.arrow_nodes - nodes)?;
        room.take_all::<Prop>(ctx.items - items)?;
        room.take_all::<u8>(held_bytes(&rec))?;
        recs.push(rec);
    }
    Ok(recs)
}

/// The bytes that `rec` holds outside the record stream besides its nodes and entries: those of text
/// and pictures, and what a gradient stop takes more than the [`Prop`] that every entry counts as.
fn held_bytes(rec: &Rec) -> usize {
    match rec {
        Rec::Stops(stops) => stops.len() * (size_of::<(u32, f64)>() - size_of::<Prop>()),
        Rec::Str(text) => text.len(),
        Rec::LinkedFile { path, .. } => path.as_ref().map_or(0, String::len),
        Rec::Data(piece) => piece.copied(),
        _ => 0,
    }
}

fn read_one(x: &mut Ctx<'_, '_>, name: &str) -> Result<Rec, Error> {
    match name {
        "MName" | "MString" => Ok(Rec::Str(sized_string(x, false)?)),
        "UString" => Ok(Rec::Str(sized_string(x, true)?)),
        "TextBlok" => Ok(Rec::Str(text_blok(x)?)),
        "PropLst" => prop_list(x),
        "ElemPropLst" | "StylePropLst" => elem_props(x),
        "GraphicStyle" => graphic_style(x),
        "AttributeHolder" => Ok(Rec::Holder { parent: x.c.id()?, value: x.c.id()? }),
        "FilterAttributeHolder" => {
            let _parent = x.c.id()?;
            let _filter = x.c.id()?;
            Ok(Rec::FilterStyle { style: x.c.id()? })
        }
        "List" | "MList" | "BrushList" => list(x),
        "Xform" => xform(x),
        "Block" => block(x),
        "Layer" => layer(x),
        "Group" => group(x, false),
        "ClipGroup" => group(x, true),
        "CompositePath" => composite(x),
        "Path" => path(x),
        "Rectangle" => rectangle(x),
        "Oval" => oval(x),
        "PolygonFigure" => polygon(x),
        "ArrowPath" => arrow_path(x),
        "VMpObj" | "AGDFont" | "TEffect" | "VDict" => bag(x),
        "BasicFill" => {
            let color = x.c.id()?;
            x.c.skip(4)?;
            Ok(Rec::Fill(FillRec::Solid(color)))
        }
        "BasicLine" => basic_line(x),
        "LinePat" => line_pat(x),
        "PatternLine" => pattern_line(x),
        "LinearFill" => linear(x, true, GradNote::None),
        "TaperedFillX" => linear(x, false, GradNote::None),
        "TaperedFill" => tapered(x),
        "ConeFill" => cone(x),
        "RadialFillX" => radial_x(x, 0, GradNote::None),
        "NewRadialFill" => radial_x(x, 23, GradNote::None),
        "RadialFill" => radial(x),
        "ContourFill" if x.version == 10 => contour(x, 2),
        "NewContourFill" if x.version == 11 => contour(x, 14),
        "MultiColorList" => stops(x),
        "LensFill" => lens(x),
        "PatternFill" => {
            let color = x.c.id()?;
            x.c.skip(8)?;
            Ok(Rec::Fill(FillRec::Pattern(color)))
        }
        "TileFill" => tile(x),
        "CustomProc" => custom(x),
        "Color6" => color6(x),
        "SpotColor6" => spot6(x),
        "TintColor6" => tint6(x),
        "ProcessColor" => process_color(x),
        "SpotColor" => named_rgb(x, 16),
        "PantoneColor" => named_rgb(x, 28),
        "TintColor" => tint_color(x),
        "TextColumn" | "TextInPath" | "TFOnPath" => text_obj(x),
        "TString" => tstring(x),
        "Paragraph" => paragraph(x),
        "ImageImport" => image_import(x),
        "SwfImport" => swf_import(x),
        "Data" => data_rec(x),
        "DataList" => data_list(x),
        "SymbolClass" => symbol_class(x),
        "SymbolInstance" => symbol_instance(x),
        "SymbolLibrary" => symbol_library(x),
        "NewBlend" => new_blend(x),
        "TabTable" => tab_table(x),
        "DateTime" => skip_rec(x, 14),
        "FHDocHeader" => skip_rec(x, 4),
        "Guides" => guides(x),
        "PerspectiveGrid" => perspective_grid(x),
        "FileDescriptor" => file_descriptor(x),
        "Procedure" | "Collector" | "Element" | "ElemList" | "Figure" | "MpObject" | "MasterPageDocMan" => skip_rec(x, 4),
        "Halftone" => {
            let _ = x.c.id()?;
            skip_rec(x, 8)
        }
        "ImageFill" => skip_rec(x, 6),
        "BendFilter" => skip_rec(x, 10),
        "DuetFilter" | "ExpandFilter" => skip_rec(x, 14),
        "FWBlurFilter" => skip_rec(x, 12),
        "FWFeatherFilter" => skip_rec(x, 8),
        "FWSharpenFilter" | "RaggedFilter" => skip_rec(x, 16),
        "FWBevelFilter" => {
            let _ = x.c.id()?;
            skip_rec(x, 28)
        }
        "SketchFilter" => skip_rec(x, 11),
        "TransformFilter" => skip_rec(x, 39),
        "GradientMaskFilter" => {
            let _ = x.c.id()?;
            Ok(Rec::None)
        }
        "OpacityFilter" => {
            let _ = x.c.id()?;
            let _ = x.c.u16()?;
            Ok(Rec::None)
        }
        "FWShadowFilter" => fw_shadow(x),
        "FWGlowFilter" => fw_glow(x),
        "MDict" => mdict(x),
        "MQuickDict" => mquick(x),
        "Envelope" => envelope(x),
        "PerspectiveEnvelope" => perspective_envelope(x),
        "EPSImport" => skip_rec(x, 38),
        "Import" => skip_rec(x, 34),
        "MasterPageElement" | "MasterPageLayerElement" => skip_rec(x, 14),
        "MasterPageLayerInstance" | "MasterPageSymbolInstance" => master_matrix(x),
        "MasterPageSymbolClass" => skip_rec(x, 12),
        "MultiBlend" => multi_blend(x),
        "BlendObject" => blend_object(x),
        "ConnectorLine" => connector(x),
        "Brush" => {
            let _ = x.c.id()?;
            let _ = x.c.id()?;
            Ok(Rec::None)
        }
        "BrushStroke" => {
            let _ = x.c.id()?;
            let _ = x.c.id()?;
            let _ = x.c.id()?;
            Ok(Rec::None)
        }
        "BrushTip" => {
            let _ = x.c.id()?;
            x.c.skip(60)?;
            if x.version >= 11 {
                x.c.skip(4)?;
            }
            Ok(Rec::None)
        }
        "CalligraphicStroke" => {
            let _ = x.c.id()?;
            x.c.skip(12)?;
            let _ = x.c.id()?;
            Ok(Rec::None)
        }
        // Marker records. In MX the following holder references this marker at
        // the current cursor position. Consuming any bytes here shifts that holder.
        "ContentFill" | "CharacterFill" => Ok(Rec::None),
        "PSFill" => {
            let color = x.c.id()?;
            let _ = x.c.id()?;
            Ok(Rec::Fill(FillRec::PostScript(color)))
        }
        "PSLine" => {
            let color = x.c.id()?;
            let _ = x.c.id()?;
            let width = x.c.fixed()?;
            Ok(Rec::Stroke(StrokeRec { color, dashes: 0, width, arrows: [0, 0], patterned: false, postscript: true }))
        }
        "LineTable" => line_table(x),
        "PathTextLineInfo" => path_text_line_info(x),
        "AGDSelection" => agd_selection(x),
        "Extrusion" => extrusion(x),
        "PathText" => path_text(x),
        _ => unknown_record(name),
    }
}

/// Refuse a record whose size is not known. The sentence names the content when the record type
/// stands for something a person can find in the drawing.
fn unknown_record(name: &str) -> Result<Rec, Error> {
    match name {
        "TextEffs" => Err("the FreeHand file has text effects, which cannot be read".into()),
        "ContourFill" | "NewContourFill" => Err("the FreeHand file has a contour gradient, which cannot be read from this FreeHand version".into()),
        _ => Err(crate::unknown_size()),
    }
}

fn skip_rec(x: &mut Ctx<'_, '_>, n: usize) -> Result<Rec, Error> {
    x.c.skip(n)?;
    Ok(Rec::None)
}

fn take_items(x: &mut Ctx<'_, '_>, n: usize, what: &str) -> Result<(), Error> {
    if x.items.saturating_add(n) > x.limits.max_entries {
        return match what {
            "list" => Err("the FreeHand file claims more list entries than can be read".into()),
            "path nodes" => Err("the FreeHand file claims more path nodes than can be read".into()),
            _ => Err("the FreeHand file claims more entries than can be read".into()),
        };
    }
    x.items += n;
    Ok(())
}

fn read_props(x: &mut Ctx<'_, '_>, n: usize) -> Result<Vec<Prop>, Error> {
    take_items(x, n, "properties")?;
    let mut v = Vec::new();
    v.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        let kind = x.c.u16()?;
        let id = x.c.u16()?;
        let num = if kind == 2 { x.c.id()? } else { x.c.u32()? };
        v.push(Prop { kind, id, num });
    }
    Ok(v)
}

fn read_pairs(x: &mut Ctx<'_, '_>, count: u16) -> Result<Vec<(u32, u32)>, Error> {
    let n = usize::from(count);
    take_items(x, n, "properties")?;
    let mut v = Vec::new();
    v.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        v.push((x.c.id()?, x.c.id()?));
    }
    Ok(v)
}

fn read_ids(x: &mut Ctx<'_, '_>, count: u16) -> Result<Vec<u32>, Error> {
    let n = usize::from(count);
    if n >= 1024 && n.saturating_mul(2) > x.c.remaining() {
        return Err("the FreeHand file claims more list entries than can be read".into());
    }
    take_items(x, n, "list")?;
    let mut v = Vec::new();
    v.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        v.push(x.c.id()?);
    }
    Ok(v)
}

fn sized_string(x: &mut Ctx<'_, '_>, utf16: bool) -> Result<String, Error> {
    let start = x.c.pos;
    let size = usize::from(x.c.u16()?);
    let len = usize::from(x.c.u16()?);
    if size > x.limits.max_string {
        return Err(crate::entries());
    }
    let total = size.checked_add(1).and_then(|n| n.checked_mul(4)).ok_or_else(crate::entries)?;
    let body = total.checked_sub(4).ok_or_else(|| x.c.fail())?;
    if body > x.c.remaining() {
        return Err(x.c.fail());
    }
    let text = if utf16 {
        let n = len.min(body / 2).min(x.limits.max_string);
        let mut units = Vec::new();
        for i in 0..n {
            let u = x.c.u16()?;
            if u == 0 {
                break;
            }
            if i == 0 && u == 0xFEFF {
                continue;
            }
            units.push(u);
        }
        String::from_utf16_lossy(&units)
    } else {
        let n = len.min(body).min(x.limits.max_string);
        let bytes = x.c.bytes(n)?;
        let cut = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        mac::decode(bytes.get(..cut).unwrap_or(bytes))
    };
    let end = start + total;
    if end < x.c.pos || end > x.c.pos + x.c.remaining() {
        return Err(x.c.fail());
    }
    x.c.pos = end;
    Ok(text)
}

fn text_blok(x: &mut Ctx<'_, '_>) -> Result<String, Error> {
    let size = usize::from(x.c.u16()?);
    let len = usize::from(x.c.u16()?);
    if size > x.limits.max_string {
        return Err(crate::entries());
    }
    let body = size.checked_mul(4).ok_or_else(crate::entries)?;
    if body > x.c.remaining() {
        return Err(x.c.fail());
    }
    let end = x.c.pos + body;
    let n = len.min(body / 2);
    if n.saturating_mul(2) > x.limits.max_string {
        return Err(crate::entries());
    }
    let mut units = Vec::new();
    for _ in 0..n {
        let u = x.c.u16()?;
        if u == 0 {
            break;
        }
        units.push(u);
    }
    x.c.pos = end;
    let decoded = char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8()).sum::<usize>();
    if decoded > x.limits.max_string {
        return Err(crate::entries());
    }
    Ok(String::from_utf16_lossy(&units))
}

fn prop_list(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let count = x.c.u16()?;
    x.c.skip(4)?;
    let pairs = read_pairs(x, count)?;
    if x.version <= 8 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 4, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::Pairs { parent: 0, pairs })
}

/// The attributes of an object or a style, headed like [`prop_list`] in every version.
fn elem_props(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let count = x.c.u16()?;
    x.c.skip(2)?;
    let parent = x.c.id()?;
    let _name = x.c.id()?;
    let pairs = read_pairs(x, count)?;
    if x.version <= 8 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 4, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::Pairs { parent, pairs })
}

fn graphic_style(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(2)?;
    let count = x.c.u16()?;
    x.c.skip(2)?;
    let parent = x.c.id()?;
    let attrs = x.c.id()?;
    let pairs = read_pairs(x, count)?;
    Ok(Rec::Graphic { parent, attrs, pairs })
}

fn list(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let count = x.c.u16()?;
    x.c.skip(6)?;
    let _kind = x.c.u16()?;
    let ids = read_ids(x, count)?;
    if x.version <= 8 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 2, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::List { ids })
}

fn component_count(f1: u8, f2: u8) -> usize {
    if f1 & 0x04 != 0 {
        return 0;
    }
    let mut n = 0;
    if f1 & 0x10 == 0 {
        n += 1;
    }
    if f2 & 0x40 != 0 {
        n += 1;
    }
    if f2 & 0x20 != 0 {
        n += 1;
    }
    if f1 & 0x20 == 0 {
        n += 1;
    }
    if f1 & 0x01 != 0 {
        n += 1;
    }
    if f1 & 0x02 != 0 {
        n += 1;
    }
    n
}

fn matrix_body(c: &mut Cur<'_>, f1: u8, f2: u8) -> Result<Matrix, Error> {
    let mut m = IDENTITY;
    if f1 & 0x04 != 0 {
        return Ok(m);
    }
    if f1 & 0x10 == 0 {
        m[0] = c.fixed()?;
    }
    if f2 & 0x40 != 0 {
        m[3] = c.fixed()?;
    }
    if f2 & 0x20 != 0 {
        m[1] = c.fixed()?;
    }
    if f1 & 0x20 == 0 {
        m[4] = c.fixed()?;
    }
    if f1 & 0x01 != 0 {
        m[2] = c.fixed()?;
    }
    if f1 & 0x02 != 0 {
        m[5] = c.fixed()?;
    }
    Ok(m)
}

fn xform(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    if x.version <= 8 {
        x.c.skip(2)?;
        let m11 = x.c.fixed()?;
        let m21 = x.c.fixed()?;
        let m12 = x.c.fixed()?;
        let m22 = x.c.fixed()?;
        let m13 = x.c.fixed()?;
        let m23 = x.c.fixed()?;
        x.c.skip(26)?;
        return Ok(Rec::Xform([m11, m12, m13, m21, m22, m23]));
    }
    let f1 = x.c.u8()?;
    let f2 = x.c.u8()?;
    let m = matrix_body(x.c, f1, f2)?;
    let g1 = x.c.u8()?;
    let g2 = x.c.u8()?;
    let _inverse = matrix_body(x.c, g1, g2)?;
    Ok(Rec::Xform(m))
}

fn flagged_matrix(x: &mut Ctx<'_, '_>) -> Result<Matrix, Error> {
    let f1 = x.c.u8()?;
    let f2 = x.c.u8()?;
    matrix_body(x.c, f1, f2)
}

fn block(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let layers = if x.version >= 11 || x.version == 9 {
        let mut ids = [0u32; 12];
        for slot in &mut ids {
            *slot = x.c.id()?;
        }
        x.c.skip(14)?;
        for _ in 0..3 {
            let _ = x.c.id()?;
        }
        x.c.skip(1)?;
        let n = if x.version < 10 { 1 } else { 4 };
        for _ in 0..n {
            let _ = x.c.id()?;
        }
        ids.get(5).copied().unwrap_or(0)
    } else if x.version == 10 {
        // The sixth id is the layer list, as in the other versions, and the seventh is the current
        // layer. The first slot is an id too, so it can hold the escaped form.
        let mut ids = [0u32; 22];
        for slot in &mut ids {
            *slot = x.c.id()?;
        }
        x.c.skip(1)?;
        let _ = x.c.id()?;
        let _ = x.c.id()?;
        ids.get(5).copied().unwrap_or(0)
    } else {
        // Two fixed-point numbers and two 32-bit numbers follow the ids, so none of them is read
        // as an id.
        let mut ids = [0u32; 11];
        for slot in &mut ids {
            *slot = x.c.id()?;
        }
        x.c.skip(16)?;
        ids.get(5).copied().unwrap_or(0)
    };
    Ok(Rec::Block { layers })
}

fn layer(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _style = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(6)?;
    let elements = x.c.id()?;
    let name = x.c.id()?;
    let visibility = x.c.u16()?;
    x.c.skip(2)?;
    Ok(Rec::Layer { elements, name, visibility })
}

fn group(x: &mut Ctx<'_, '_>, clip: bool) -> Result<Rec, Error> {
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(4)?;
    let elements = x.c.id()?;
    let xform = x.c.id()?;
    Ok(Rec::Group { style, elements, xform, clip })
}

fn composite(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(4)?;
    Ok(Rec::Composite { style, elements: x.c.id()? })
}

fn read_nodes(x: &mut Ctx<'_, '_>, count: u32) -> Result<Vec<Node3>, Error> {
    let n = usize::try_from(count).unwrap_or(usize::MAX);
    let need = n.saturating_mul(27);
    if x.nodes.saturating_add(n) > x.limits.max_nodes || (n >= 1024 && need > x.c.remaining()) {
        return Err("the FreeHand file claims more path nodes than can be read".into());
    }
    x.nodes += n;
    node_list(x, n)
}

/// `n` path nodes. The caller has checked them against a limit, or drops them after its record.
fn node_list(x: &mut Ctx<'_, '_>, n: usize) -> Result<Vec<Node3>, Error> {
    let mut nodes = Vec::new();
    nodes.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        x.c.skip(3)?;
        let ax = x.c.fixed()?;
        let ay = x.c.fixed()?;
        let ix = x.c.fixed()?;
        let iy = x.c.fixed()?;
        let ox = x.c.fixed()?;
        let oy = x.c.fixed()?;
        nodes.push(Node3 { a: [ax, ay], cin: [ix, iy], cout: [ox, oy] });
    }
    Ok(nodes)
}

fn path(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(9)?;
    let flags = x.c.u8()?;
    let count = x.c.u16()?;
    let nodes = read_nodes(x, u32::from(count))?;
    if x.version <= 8 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 27, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::Path { style, closed: flags & 1 != 0, even_odd: flags & 2 != 0, nodes })
}

fn rectangle(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(8)?;
    let xform = x.c.id()?;
    let b = [x.c.fixed()?, x.c.fixed()?, x.c.fixed()?, x.c.fixed()?];
    let rx = x.c.fixed()?;
    let ry = x.c.fixed()?;
    if x.version >= 11 {
        for _ in 0..6 {
            let _ = x.c.fixed()?;
        }
        x.c.skip(9)?;
    }
    Ok(Rec::Shape(ShapeRec::Rect { style, xform, b, rx, ry }))
}

fn oval(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(8)?;
    let xform = x.c.id()?;
    let b = [x.c.fixed()?, x.c.fixed()?, x.c.fixed()?, x.c.fixed()?];
    let arc = if x.version >= 11 {
        let start = x.c.fixed()?;
        let end = x.c.fixed()?;
        let pie = x.c.u8()? != 0;
        x.c.skip(1)?;
        if start.is_finite() && end.is_finite() && (start - end).abs() > 1e-4 { Some((start, end, pie)) } else { None }
    } else {
        None
    };
    Ok(Rec::Shape(ShapeRec::Oval { style, xform, b, arc }))
}

fn polygon(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    x.c.skip(12)?;
    let xform = x.c.id()?;
    let n = x.c.u16()?;
    let even_odd = x.c.u8()? != 0;
    let cx = x.c.fixed()?;
    let cy = x.c.fixed()?;
    let r1 = x.c.fixed()?;
    let r2 = x.c.fixed()?;
    let a1 = x.c.fixed()?;
    let a2 = x.c.fixed()?;
    x.c.skip(8)?;
    Ok(Rec::Shape(ShapeRec::Poly { style, xform, n, even_odd, cx, cy, r1, r2, a1, a2 }))
}

fn arrow_path(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let _style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(10)?;
    let count = x.c.u16()?;
    let _miter = x.c.fixed()?;
    let kind = x.c.u16()?;
    x.c.skip(2)?;
    // Version 8 stores the unused room as well, so the capacity sizes the record there.
    let live = if x.version <= 8 { count.min(capacity) } else { count };
    let spent = x.arrow_nodes.saturating_add(usize::from(live));
    let nodes = if spent > x.limits.max_nodes {
        x.c.skip(mul_size(u32::from(live), 27, x.limits.max_decompressed)?)?;
        None
    } else {
        x.arrow_nodes = spent;
        Some(node_list(x, usize::from(live))?)
    };
    if x.version <= 8 {
        x.c.skip(mul_size(u32::from(capacity - live), 27, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::Arrow(ArrowRec { nodes, kind }))
}

fn bag(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(4)?;
    let n = usize::from(x.c.u16()?);
    x.c.skip(2)?;
    Ok(Rec::Props(read_props(x, n)?))
}

fn basic_line(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let color = x.c.id()?;
    let dashes = x.c.id()?;
    let arrows = [x.c.id()?, x.c.id()?];
    let _miter = x.c.fixed()?;
    let width = x.c.fixed()?;
    x.c.skip(4)?;
    Ok(Rec::Stroke(StrokeRec { color, dashes, width, arrows, patterned: false, postscript: false }))
}

fn line_pat(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = x.c.u16()?;
    x.c.skip(8)?;
    let n = usize::from(count);
    take_items(x, n, "dash pattern")?;
    let mut lens = Vec::new();
    lens.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        lens.push(x.c.fixed()?);
    }
    Ok(Rec::Dashes(lens))
}

fn pattern_line(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let color = x.c.id()?;
    x.c.skip(8)?;
    let _miter = x.c.fixed()?;
    let width = x.c.fixed()?;
    x.c.skip(4)?;
    Ok(Rec::Stroke(StrokeRec { color, dashes: 0, width, arrows: [0, 0], patterned: true, postscript: false }))
}

fn linear(x: &mut Ctx<'_, '_>, tail16: bool, note: GradNote) -> Result<Rec, Error> {
    let c1 = x.c.id()?;
    let c2 = x.c.id()?;
    let angle = x.c.fixed()?;
    x.c.skip(8)?;
    let stops = x.c.id()?;
    if tail16 {
        x.c.skip(16)?;
    }
    Ok(Rec::Fill(FillRec::Linear { c1, c2, angle, stops, note }))
}

fn tapered(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let c1 = x.c.id()?;
    let c2 = x.c.id()?;
    let angle = x.c.fixed()?;
    x.c.skip(4)?;
    Ok(Rec::Fill(FillRec::Linear { c1, c2, angle, stops: 0, note: GradNote::Tapered }))
}

fn cone(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let c1 = x.c.id()?;
    let c2 = x.c.id()?;
    let _angle = x.c.fixed()?;
    let _cx = x.c.fixed()?;
    let _cy = x.c.fixed()?;
    let mx = x.version == 11;
    if mx {
        x.c.skip(4)?;
    }
    let stops = x.c.id()?;
    x.c.skip(if mx { 14 } else { 16 })?;
    Ok(Rec::Fill(FillRec::Linear { c1, c2, angle: 0.0, stops, note: GradNote::Cone }))
}

fn radial_x(x: &mut Ctx<'_, '_>, extra: usize, note: GradNote) -> Result<Rec, Error> {
    let c1 = x.c.id()?;
    let c2 = x.c.id()?;
    let cx = x.c.fixed()?;
    let cy = x.c.fixed()?;
    x.c.skip(8)?;
    let stops = x.c.id()?;
    if extra > 0 {
        x.c.skip(extra)?;
    }
    Ok(Rec::Fill(FillRec::Radial { c1, c2, cx, cy, stops, note }))
}

fn radial(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let c1 = x.c.id()?;
    let c2 = x.c.id()?;
    let cx = x.c.fixed()?;
    let cy = x.c.fixed()?;
    x.c.skip(4)?;
    Ok(Rec::Fill(FillRec::Radial { c1, c2, cx, cy, stops: 0, note: GradNote::None }))
}

/// A contour gradient: two colors, the center, four words and the stop list, then `tail` bytes.
fn contour(x: &mut Ctx<'_, '_>, tail: usize) -> Result<Rec, Error> {
    let c1 = x.c.id()?;
    let c2 = x.c.id()?;
    let cx = x.c.fixed()?;
    let cy = x.c.fixed()?;
    x.c.skip(8)?;
    let stops = x.c.id()?;
    x.c.skip(tail)?;
    Ok(Rec::Fill(FillRec::Radial { c1, c2, cx, cy, stops, note: GradNote::Contour }))
}

fn stops(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = x.c.u16()?;
    x.c.skip(2)?;
    let n = usize::from(count);
    take_items(x, n, "gradient stops")?;
    let mut v = Vec::new();
    v.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        let color = x.c.id()?;
        let pos = x.c.fixed()?;
        x.c.skip(4)?;
        v.push((color, pos));
    }
    Ok(Rec::Stops(v))
}

fn lens(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let color = x.c.id()?;
    x.c.skip(6)?;
    let value = x.c.fixed()?;
    x.c.skip(27)?;
    let mode = x.c.u8()?;
    Ok(Rec::Fill(FillRec::Lens { color, value, mode }))
}

fn tile(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let xform = x.c.id()?;
    let art = x.c.id()?;
    let unknown = (x.c.u32()? | x.c.u32()?) != 0;
    let scale = [x.c.fixed()?, x.c.fixed()?];
    let offset = [x.c.fixed()?, x.c.fixed()?];
    let turn = x.c.fixed()?;
    Ok(Rec::Fill(FillRec::Tile(TileRec { xform, art, unknown, scale, offset, turn })))
}

fn custom(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = x.c.u16()?;
    let _name = x.c.id()?;
    x.c.skip(4)?;
    let n = usize::from(count);
    take_items(x, n, "custom paint")?;
    let mut color = 0u32;
    let mut width = None;
    for _ in 0..n {
        let kind = x.c.u8()?;
        match kind {
            0 => {
                x.c.skip(7)?;
                let id = x.c.id()?;
                if color == 0 {
                    color = id;
                }
            }
            2 => {
                x.c.skip(3)?;
                let w = x.c.fixed()?;
                x.c.skip(2)?;
                if width.is_none() {
                    width = Some(w);
                }
            }
            3 | 4 => {
                x.c.skip(3)?;
                let _ = x.c.fixed()?;
                x.c.skip(2)?;
            }
            _ => x.c.skip(9)?,
        }
    }
    Ok(Rec::Fill(FillRec::Custom { color, width }))
}

fn channel(c: &mut Cur<'_>) -> Result<f64, Error> {
    Ok((f64::from(c.u16()?) / 65535.0).clamp(0.0, 1.0))
}

fn rgb3(c: &mut Cur<'_>) -> Result<(f64, f64, f64), Error> {
    Ok((channel(c)?, channel(c)?, channel(c)?))
}

/// Four bytes follow the RGB values, then an id from version 10 on, then the ink amounts.
fn color6(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let inks = x.c.u16()?;
    let _name = x.c.id()?;
    let rgb = rgb3(x.c)?;
    x.c.skip(4)?;
    if x.version >= 10 {
        let _other = x.c.id()?;
    }
    x.c.skip(mul_size(u32::from(inks), 4, x.limits.max_decompressed)?)?;
    Ok(Rec::Color(ColorRec::Rgb(rgb.0, rgb.1, rgb.2)))
}

fn spot6(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let words = x.c.u16()?;
    let _name = x.c.id()?;
    let rgb = rgb3(x.c)?;
    x.c.skip(if x.version >= 10 { 18 } else { 16 })?;
    x.c.skip(mul_size(u32::from(words), 4, x.limits.max_decompressed)?)?;
    Ok(Rec::Color(ColorRec::Rgb(rgb.0, rgb.1, rgb.2)))
}

/// The base color comes two bytes later from version 10. The tint amount follows it: 100 percent is
/// `0xFFFF`, which starts a four-byte id when it is read as one.
fn tint6(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let inks = x.c.u16()?;
    let _name = x.c.id()?;
    let rgb = rgb3(x.c)?;
    x.c.skip(if x.version >= 10 { 6 } else { 4 })?;
    let _base = x.c.id()?;
    let _tint = x.c.u16()?;
    x.c.skip(2)?;
    x.c.skip(mul_size(u32::from(inks), 4, x.limits.max_decompressed)?)?;
    Ok(Rec::Color(ColorRec::Rgb(rgb.0, rgb.1, rgb.2)))
}

fn cmyk_rgb(c: u16, m: u16, y: u16, k: u16) -> (f64, f64, f64) {
    let u = |v: u16| f64::from(v) / 65535.0;
    let (c, m, y, k) = (u(c), u(m), u(y), u(k));
    ((1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k))
}

fn process_color(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _name = x.c.id()?;
    x.c.skip(2)?;
    let (r, g, b) = rgb3(x.c)?;
    x.c.skip(4)?;
    if r == 0.0 && g == 0.0 && b == 0.0 {
        let k = x.c.u16()?;
        let c = x.c.u16()?;
        let m = x.c.u16()?;
        let y = x.c.u16()?;
        let (r, g, b) = cmyk_rgb(c, m, y, k);
        Ok(Rec::Color(ColorRec::Rgb(r, g, b)))
    } else {
        x.c.skip(8)?;
        Ok(Rec::Color(ColorRec::Rgb(r, g, b)))
    }
}

fn named_rgb(x: &mut Ctx<'_, '_>, tail: usize) -> Result<Rec, Error> {
    let _name = x.c.id()?;
    x.c.skip(2)?;
    let rgb = rgb3(x.c)?;
    x.c.skip(tail)?;
    Ok(Rec::Color(ColorRec::Rgb(rgb.0, rgb.1, rgb.2)))
}

fn tint_color(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _name = x.c.id()?;
    x.c.skip(2)?;
    let (r, g, b) = rgb3(x.c)?;
    x.c.skip(4)?;
    if r == 0.0 && g == 0.0 && b == 0.0 {
        let base = x.c.id()?;
        let tint = x.c.u16()?;
        x.c.skip(2)?;
        Ok(Rec::Color(ColorRec::Tint { base, tint }))
    } else {
        let _ = x.c.id()?;
        x.c.skip(4)?;
        Ok(Rec::Color(ColorRec::Rgb(r, g, b)))
    }
}

fn text_obj(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(4)?;
    let count = usize::from(x.c.u16()?);
    x.c.skip(2)?;
    let _style = x.c.id()?;
    let _parent = x.c.id()?;
    x.c.skip(8)?;
    let xform = x.c.id()?;
    let text = x.c.id()?;
    let attrs = x.c.id()?;
    let props = read_props(x, count)?;
    Ok(Rec::Text(TextRec { xform, text, attrs, props }))
}

fn tstring(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let count = x.c.u16()?;
    x.c.skip(16)?;
    let paras = read_ids(x, count)?;
    if x.version < 9 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 2, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::Story { paras })
}

fn paragraph(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let count = x.c.u16()?;
    x.c.skip(2)?;
    let _style = x.c.id()?;
    let block = x.c.id()?;
    let n = usize::from(count);
    take_items(x, n, "text runs")?;
    let mut runs = Vec::new();
    runs.try_reserve(n).map_err(|_| crate::no_memory())?;
    for _ in 0..n {
        let start = x.c.u16()?;
        let style = x.c.id()?;
        x.c.skip(20)?;
        runs.push((start, style));
    }
    if x.version <= 8 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 24, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::Paragraph(ParaRec { block, runs }))
}

/// Version 9 added the id of a format name before the data list, and the name itself at the end.
fn image_import(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    if x.version > 3 {
        x.c.skip(4)?;
    }
    x.c.skip(4)?;
    if x.version > 8 {
        let _format = x.c.id()?;
    }
    let data = x.c.id()?;
    let link = x.c.id()?;
    let xform = x.c.id()?;
    let b = [x.c.fixed()?, x.c.fixed()?, x.c.fixed()?, x.c.fixed()?];
    // The lowest bit is Transparent. The meaning of the other bits is not known.
    let transparent = x.c.u16()? & 1 != 0;
    x.c.skip(16)?;
    if x.version > 8 {
        let _format = x.c.cstr(1024)?;
    }
    if x.version >= 11 {
        x.c.skip(2)?;
    }
    Ok(Rec::Image(ImageRec { style, data, link, xform, b, transparent }))
}

fn swf_import(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    x.c.skip(8)?;
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    for _ in 0..4 {
        let _ = x.c.fixed()?;
    }
    x.c.skip(7)?;
    Ok(Rec::Movie)
}

fn data_rec(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let blocks = u32::from(x.c.u16()?);
    let nbytes = usize::try_from(x.c.u32()?).map_err(|_| crate::entries())?;
    if nbytes > x.limits.max_decompressed {
        return Err(crate::entries());
    }
    let pad_to = mul_size(blocks, 4, x.limits.max_decompressed)?;
    if pad_to < nbytes {
        return Err(x.c.fail());
    }
    // A cursor that does not own its stream copies the piece, so the sizes are checked first.
    let piece = x.c.piece(nbytes)?;
    x.c.skip(pad_to - nbytes)?;
    Ok(Rec::Data(piece))
}

fn data_list(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = x.c.u16()?;
    let _total = x.c.u32()?;
    x.c.skip(4)?;
    Ok(Rec::DataList(read_ids(x, count)?))
}

fn symbol_class(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _name = x.c.id()?;
    let group = x.c.id()?;
    let _date = x.c.id()?;
    let _library = x.c.id()?;
    let _list = x.c.id()?;
    Ok(Rec::SymbolClass { group })
}

fn symbol_instance(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _style = x.c.id()?;
    let _parent = x.c.id()?;
    x.c.skip(8)?;
    let class = x.c.id()?;
    let matrix = flagged_matrix(x)?;
    Ok(Rec::SymbolInstance { class, matrix })
}

fn symbol_library(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(2)?;
    let count = x.c.u16()?;
    x.c.skip(8)?;
    let n = u32::from(count).saturating_add(3);
    if n > 100_000 {
        return Err(crate::entries());
    }
    for _ in 0..n {
        let _ = x.c.id()?;
    }
    Ok(Rec::None)
}

/// The head both blend records share. The lists hold the blended objects, then the paths of the
/// first object and those of the last.
fn blend_lists(x: &mut Ctx<'_, '_>) -> Result<[u32; 3], Error> {
    let _style = x.c.id()?;
    let _parent = x.c.id()?;
    x.c.skip(8)?;
    Ok([x.c.id()?, x.c.id()?, x.c.id()?])
}

/// The 26 bytes both blend records have after their lists: the number of steps, then where the
/// first and the last step sit between the two objects, in percent. `None` when the steps are not
/// spaced evenly from one object to the other, or their number is not one a live blend takes.
fn blend_steps(x: &mut Ctx<'_, '_>) -> Result<Option<u32>, Error> {
    let steps = x.c.u32()?;
    x.c.skip(4)?;
    let (first, last) = (x.c.fixed()?, x.c.fixed()?);
    x.c.skip(10)?;
    let gap = 100.0 / (f64::from(steps) + 1.0);
    // FreeHand stores the percentages a few 65536ths off.
    let even = (first - gap).abs() < 0.01 && (last - (100.0 - gap)).abs() < 0.01;
    Ok((even && (1..=1000).contains(&steps)).then_some(steps))
}

fn new_blend(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let lists = blend_lists(x)?;
    Ok(Rec::Blend { lists, steps: blend_steps(x)? })
}

fn tab_table(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = u32::from(x.c.u16()?);
    let _count = x.c.u16()?;
    x.c.skip(mul_size(capacity, 6, x.limits.max_decompressed)?)?;
    Ok(Rec::None)
}

fn guides(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = u32::from(x.c.u16()?);
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    x.c.skip(4)?;
    let rest = mul_size(count, 8, x.limits.max_decompressed)?.saturating_add(12);
    x.c.skip(rest)?;
    Ok(Rec::None)
}

fn perspective_grid(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let mut found = false;
    for _ in 0..4096 {
        if x.c.remaining() == 0 {
            break;
        }
        if x.c.u8()? == 0 {
            found = true;
            break;
        }
    }
    if !found {
        return Err(x.c.fail());
    }
    x.c.skip(58)?;
    Ok(Rec::None)
}

/// The bytes at the end are the name of a platform, the full path, each ended by a zero, and bytes
/// that mean nothing.
fn file_descriptor(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let name = x.c.id()?;
    let _ = x.c.id()?;
    x.c.skip(5)?;
    let n = usize::from(x.c.u16()?);
    let mut parts = x.c.bytes(n)?.split(|b| *b == 0);
    let _platform = parts.next();
    // The last part has no zero after it.
    let path = parts.next().filter(|_| parts.next().is_some());
    let path = path.filter(|p| !p.is_empty() && p.iter().all(|b| (0x20..0x7F).contains(b)));
    let path = path.and_then(|p| std::str::from_utf8(p).ok()).map(str::to_string);
    Ok(Rec::LinkedFile { name, path })
}

fn fw_shadow(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _ = x.c.id()?;
    x.c.skip(2)?;
    let _ = x.c.u8()?;
    let _ = x.c.u8()?;
    let _ = x.c.fixed()?;
    x.c.skip(2)?;
    let _ = x.c.u16()?;
    let _ = x.c.fixed()?;
    x.c.skip(2)?;
    let _ = x.c.u16()?;
    Ok(Rec::None)
}

fn fw_glow(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _ = x.c.id()?;
    x.c.skip(3)?;
    let _ = x.c.u8()?;
    let _ = x.c.fixed()?;
    x.c.skip(2)?;
    let _ = x.c.u16()?;
    let _ = x.c.fixed()?;
    let _ = x.c.fixed()?;
    Ok(Rec::None)
}

fn mdict(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let count = x.c.u16()?;
    x.c.skip(2)?;
    let _pairs = read_pairs(x, count)?;
    if x.version <= 8 {
        let extra = u32::from(capacity.saturating_sub(count));
        x.c.skip(mul_size(extra, 4, x.limits.max_decompressed)?)?;
    }
    Ok(Rec::None)
}

fn mquick(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = u32::from(x.c.u16()?);
    let bytes = mul_size(count, 4, x.limits.max_decompressed)?.saturating_add(5);
    x.c.skip(bytes)?;
    Ok(Rec::None)
}

fn envelope(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(2)?;
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    x.c.skip(14)?;
    let count1 = u32::from(x.c.u16()?);
    let _ = x.c.id()?;
    x.c.skip(19)?;
    let count2 = u32::from(x.c.u16()?);
    let a = mul_size(count2, 4, x.limits.max_decompressed)?;
    let b = mul_size(count1, 27, x.limits.max_decompressed)?;
    x.c.skip(a.saturating_add(b))?;
    Ok(Rec::None)
}

/// An [`envelope`] record with four more bytes before its nodes.
fn perspective_envelope(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let style = x.c.id()?;
    let _parent = x.c.id()?;
    x.c.skip(14)?;
    let count = x.c.u16()?;
    let art = x.c.id()?;
    let at = [x.c.u32()?, x.c.u32()?, x.c.u32()?, x.c.u32()?];
    x.c.skip(3)?;
    // How much of its side each piece of the outline covers. The corners are enough to place the art.
    let shares = u32::from(x.c.u16()?);
    x.c.skip(mul_size(shares, 4, x.limits.max_decompressed)?)?;
    x.c.skip(4)?;
    // Only the four corners are kept, so these nodes do not count in the limit for those of paths.
    let nodes = node_list(x, usize::from(count))?;
    // As in a path, version 8 also stores the room left for more nodes.
    if x.version <= 8 {
        x.c.skip(mul_size(u32::from(capacity.saturating_sub(count)), 27, x.limits.max_decompressed)?)?;
    }
    let node = |i: u32| nodes.get(usize::try_from(i).ok()?).map(|node| node.a);
    let corners = match at.map(node) {
        [Some(a), Some(b), Some(c), Some(d)] => Some([a, b, c, d]),
        _ => None,
    };
    let plain = nodes.len() == 4 && nodes.iter().all(|node| node.cin == node.a && node.cout == node.a);
    Ok(Rec::Perspective(PerspectiveRec { style, art, corners, plain }))
}

fn master_matrix(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(14)?;
    let f1 = x.c.u8()?;
    let f2 = x.c.u8()?;
    let n = component_count(f1, f2).saturating_mul(4);
    x.c.skip(n)?;
    x.c.skip(2)?;
    Ok(Rec::None)
}

/// A blend of groups: a [`new_blend`] record, then six bytes and a six-byte entry for each path in
/// its last two lists.
fn multi_blend(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let count = u32::from(x.c.u16()?);
    let lists = blend_lists(x)?;
    let steps = blend_steps(x)?;
    let tail = mul_size(count, 6, x.limits.max_decompressed)?.saturating_add(6);
    x.c.skip(tail)?;
    Ok(Rec::Blend { lists, steps })
}

fn blend_object(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    x.c.skip(8)?;
    let _ = x.c.id()?;
    x.c.skip(16)?;
    Ok(Rec::None)
}

fn connector(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    x.c.skip(20)?;
    let count = u32::from(x.c.u16()?);
    let nodes = mul_size(count, 27, x.limits.max_decompressed)?;
    x.c.skip(nodes.saturating_add(46))?;
    Ok(Rec::None)
}

fn line_table(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let capacity = x.c.u16()?;
    let lines = x.c.u16()?;
    let count = match x.version {
        10.. => lines,
        9 => capacity,
        _ => lines.min(capacity),
    };
    let n = usize::from(count);
    take_items(x, n, "line table")?;
    let mut only = None;
    for i in 0..n {
        if i == 0 && lines == 1 {
            let place = [x.c.fixed()?, x.c.fixed()?, x.c.fixed()?];
            only = Some(LineRec { place, start: x.c.u16()?, len: x.c.u16()? });
            x.c.skip(32)?;
        } else {
            x.c.skip(48)?;
        }
        let _ = x.c.id()?;
    }
    if x.version <= 8 {
        // An unused row can hold old bytes, so its last two are not read as an id.
        x.c.skip(mul_size(u32::from(capacity - count), 50, x.limits.max_decompressed)?)?;
    }
    Ok(only.map_or(Rec::None, Rec::OnlyLine))
}

/// A cache of the last layout of text on a path: a row count, two numbers, and rows of four
/// numbers. None of them is needed to lay the text out again.
fn path_text_line_info(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let rows = u32::from(x.c.u16()?);
    x.c.skip(mul_size(rows, 8, x.limits.max_decompressed)?.saturating_add(4))?;
    Ok(Rec::None)
}

fn agd_selection(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let n = u32::from(x.c.u16()?);
    let bytes = mul_size(n, 4, x.limits.max_decompressed)?.saturating_add(6);
    x.c.skip(bytes)?;
    Ok(Rec::None)
}

fn extrusion(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let start = x.c.pos;
    let f1 = x.c.peek_at(start + 96)?;
    let f2 = x.c.peek_at(start + 97)?;
    let comp = component_count(f1, f2).saturating_mul(4);
    let total = 98usize.checked_add(comp).ok_or_else(crate::entries)?;
    x.c.skip(total)?;
    Ok(Rec::None)
}

fn path_text(x: &mut Ctx<'_, '_>) -> Result<Rec, Error> {
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    x.c.skip(2)?;
    let _len = x.c.u16()?;
    x.c.skip(4)?;
    let _ = x.c.id()?;
    let _ = x.c.id()?;
    Ok(Rec::None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mx_gradient_records_keep_the_stops_and_next_record_aligned() {
        for (name, stop_at, size) in [("ConeFill", 20, 36), ("NewContourFill", 20, 36)] {
            let mut bytes = vec![0; size];
            bytes[stop_at..stop_at + 2].copy_from_slice(&1u16.to_be_bytes());
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 11, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            let record = read_one(&mut ctx, name).expect("MX gradient");
            let stops = match record {
                Rec::Fill(FillRec::Radial { stops, .. } | FillRec::Linear { stops, .. }) => stops,
                _ => panic!("expected a gradient"),
            };
            assert_eq!(stops, 1, "{name}");
            assert_eq!(cursor.remaining(), 0, "{name}");
        }
    }

    #[test]
    fn a_contour_gradient_leaves_the_next_record_aligned() {
        for (name, version, tail) in [("ContourFill", 10, 2), ("NewContourFill", 11, 14)] {
            for (first, c1) in [(&[0, 5][..], 5), (&[0xff, 0xff, 0xf0, 0x00], 0x1_0F00)] {
                let mut bytes = first.to_vec();
                bytes.extend_from_slice(&[0, 6]);
                bytes.extend_from_slice(&[0, 0, 0x40, 0, 0, 0, 0xc0, 0]);
                bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
                bytes.extend_from_slice(&[0, 9]);
                bytes.extend(std::iter::repeat_n(0x5a, tail));
                bytes.extend_from_slice(&[0, 0, 0, 7]);
                let mut cursor = Cur::new(&bytes);
                let mut ctx = Ctx { c: &mut cursor, version, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
                match read_one(&mut ctx, name) {
                    Ok(Rec::Fill(FillRec::Radial { c1: a, c2: 6, cx, cy, stops: 9, note: GradNote::Contour })) => {
                        assert_eq!((a, cx, cy), (c1, 0.25, 0.75), "{name} {first:?}");
                    }
                    other => panic!("{name} {first:?}: {other:?}"),
                }
                assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })), "{name} {first:?}");
                assert_eq!(cursor.remaining(), 0, "{name} {first:?}");
            }
        }
    }

    #[test]
    fn a_full_tint_leaves_the_next_record_aligned_in_every_version() {
        for version in 8..=11u8 {
            for base in [5, 0x1_0F00] {
                let tint = crate::synth::tint6_at([0xFFFF, 0, 0], base, version);
                let ids = if base == 5 { 0 } else { 2 };
                assert_eq!(tint.len(), if version >= 10 { 38 } else { 36 } + ids, "v{version} {base}");
                let read = read_then_holder("TintColor6", tint, version.into());
                assert!(matches!(read, Rec::Color(ColorRec::Rgb(1.0, 0.0, 0.0))), "v{version} {base}: {read:?}");
            }
        }
    }

    #[test]
    fn a_tint_is_as_long_as_its_ink_amounts() {
        for version in 8..=11u8 {
            // The synthetic tint has four ink amounts, 16 bytes at its end.
            let mut tint = crate::synth::tint6_at([0, 0xFFFF, 0], 5, version);
            tint[1] = 2;
            tint.truncate(tint.len() - 8);
            let read = read_then_holder("TintColor6", tint, version.into());
            assert!(matches!(read, Rec::Color(ColorRec::Rgb(0.0, 1.0, 0.0))), "v{version}: {read:?}");
        }
    }

    #[test]
    fn a_color_with_more_ink_amounts_than_the_file_is_refused() {
        for name in ["Color6", "TintColor6"] {
            let mut bytes = vec![0xFF, 0xFF];
            bytes.extend([0; 64]);
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 8, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            let error = read_one(&mut ctx, name).unwrap_err().to_string();
            assert_eq!(error, "the FreeHand file is cut off in a record", "{name}");
        }
    }

    /// From version 9, `Paragraph` and `MDict` store only the rows they use.
    #[test]
    fn room_for_more_rows_adds_no_bytes_from_version_9() {
        for version in 9..=11 {
            let mut para = vec![0, 3, 0, 1, 0, 0, 0, 3, 0, 4, 0, 0, 0, 9];
            para.extend([0; 20]);
            let Rec::Paragraph(read) = read_then_holder("Paragraph", para, version) else { panic!("v{version}") };
            assert_eq!((read.block, read.runs), (4, vec![(0, 9)]), "v{version}");
            read_then_holder("MDict", vec![0, 3, 0, 1, 0, 0, 0, 5, 0, 6], version);
        }
    }

    #[test]
    fn a_process_color_is_as_long_as_its_ink_amounts() {
        for (version, head) in [(8, 14), (9, 14), (10, 16), (11, 16)] {
            for inks in [0, 3, 5, 7] {
                let mut bytes = vec![0, inks, 0, 0, 0xFF, 0xFF];
                bytes.resize(head, 0);
                // The first two bytes start a four-byte id when they are read as one.
                bytes.extend(std::iter::repeat_n(0xFF, 4 * usize::from(inks)));
                let read = read_then_holder("Color6", bytes, version);
                assert!(matches!(read, Rec::Color(ColorRec::Rgb(1.0, 0.0, 0.0))), "v{version} {inks} inks: {read:?}");
            }
        }
    }

    #[test]
    fn a_dash_pattern_with_no_dashes_leaves_the_next_record_aligned() {
        for version in 8..=11 {
            for dashes in [&[][..], &[8.0, 4.0]] {
                let mut bytes = vec![0, dashes.len() as u8];
                bytes.extend([0x5A; 8]);
                for dash in dashes {
                    bytes.extend(((dash * 65536.0) as i32).to_be_bytes());
                }
                let Rec::Dashes(read) = read_then_holder("LinePat", bytes, version) else { panic!("v{version} {dashes:?}") };
                assert_eq!(read, dashes, "v{version}");
            }
        }
    }

    /// Rows a version 8 record has room for and does not use are stored too, and can hold old bytes.
    /// Each row here is `0xFF`, so a reader that takes one for a used row reads long ids.
    #[test]
    fn unused_rows_in_version_8_leave_the_next_record_aligned() {
        for unused in [0, 1, 3] {
            let rows = |head: &[u8], used: &[u8], size: usize| {
                let mut bytes = vec![0, 1 + unused, 0, 1];
                bytes.extend_from_slice(head);
                bytes.extend_from_slice(used);
                bytes.extend(std::iter::repeat_n(0xFF, size * usize::from(unused)));
                bytes
            };
            let mut run = vec![0, 0, 0, 9];
            run.extend([0; 20]);
            let Rec::Paragraph(para) = read_then_holder("Paragraph", rows(&[0, 0, 0, 3, 0, 4], &run, 24), 8) else { panic!("{unused}") };
            assert_eq!((para.block, para.runs), (4, vec![(0, 9)]), "{unused} unused");
            read_then_holder("MDict", rows(&[0, 0], &[0, 5, 0, 6], 4), 8);
            read_then_holder("LineTable", rows(&[], &[0; 50], 50), 8);
        }
    }

    #[test]
    fn a_version_8_record_with_more_unused_rows_than_the_file_is_refused() {
        for name in ["Paragraph", "MDict", "LineTable"] {
            let mut bytes = vec![0xFF, 0xFF, 0, 1];
            bytes.extend([0; 64]);
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 8, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            let error = read_one(&mut ctx, name).unwrap_err().to_string();
            assert_eq!(error, "the FreeHand file is cut off in a record", "{name}");
        }
    }

    #[test]
    fn a_version_8_block_ends_with_numbers_that_are_not_ids() {
        let mut bytes: Vec<u8> = (1..=11u16).flat_map(u16::to_be_bytes).collect();
        bytes.extend([0xFF; 16]);
        assert!(matches!(read_then_holder("Block", bytes, 8), Rec::Block { layers: 6 }));
    }

    /// Reads `bytes` as one record, then checks that the record stored after it is read whole.
    fn read_then_holder(name: &str, mut bytes: Vec<u8>, version: u16) -> Rec {
        bytes.extend_from_slice(&[0, 0, 0, 7]);
        let mut cursor = Cur::new(&bytes);
        let mut ctx = Ctx { c: &mut cursor, version, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
        let read = read_one(&mut ctx, name).unwrap_or_else(|e| panic!("{name} v{version}: {e}"));
        assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })), "after {name} v{version}");
        assert_eq!(cursor.remaining(), 0, "after {name} v{version}");
        read
    }

    #[test]
    fn a_custom_paint_with_an_extended_color_id_leaves_the_next_record_aligned() {
        let mut bytes = vec![0, 1, 0, 0, 0, 0, 0, 0];
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&[0xff, 0xff, 0xf0, 0x00]);
        bytes.extend_from_slice(&[0, 0, 0, 7]);
        let mut cursor = Cur::new(&bytes);
        let mut ctx = Ctx { c: &mut cursor, version: 11, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
        assert!(matches!(custom(&mut ctx), Ok(Rec::Fill(FillRec::Custom { color: 0x1_0F00, width: None }))));
        assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })));
    }

    #[test]
    fn an_attribute_list_leaves_the_next_record_aligned_in_every_version() {
        // Two pairs in a list with room for two, two in a list with room for three, and none.
        let full = [0, 2, 0, 2, 0, 2, 0, 5, 0, 6, 0, 1, 0, 7, 0, 2, 0, 9];
        let spare = [0, 3, 0, 2, 0, 3, 0, 5, 0, 6, 0, 1, 0, 7, 0, 2, 0, 9];
        let empty = [0, 0, 0, 0, 0, 0, 0, 5, 0, 6];
        let two = [(1, 7), (2, 9)];
        for name in ["ElemPropLst", "StylePropLst"] {
            for version in 8..=11 {
                for (record, unused, expected) in [(&full[..], 0, &two[..]), (&spare[..], 4, &two[..]), (&empty[..], 0, &[][..])] {
                    let mut bytes = record.to_vec();
                    if version == 8 {
                        // Not zero, so a reader that takes it for a record is caught.
                        bytes.extend(std::iter::repeat_n(0x5A, unused));
                    }
                    bytes.extend_from_slice(&[0, 0, 0, 7]);
                    let mut cursor = Cur::new(&bytes);
                    let mut ctx = Ctx { c: &mut cursor, version, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
                    let Ok(Rec::Pairs { parent: 5, pairs }) = read_one(&mut ctx, name) else { panic!("{name} v{version} {record:?}") };
                    assert_eq!(pairs, expected, "{name} v{version}");
                    assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })), "{name} v{version} {record:?}");
                }
            }
        }
    }

    #[test]
    fn a_version_8_attribute_list_with_more_room_than_the_file_is_refused() {
        let mut cursor = Cur::new(&[0xff, 0xff, 0, 1, 0xff, 0xff, 0, 5, 0, 6, 0, 1, 0, 7]);
        let mut ctx = Ctx { c: &mut cursor, version: 8, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
        let error = read_one(&mut ctx, "ElemPropLst").unwrap_err().to_string();
        assert_eq!(error, "the FreeHand file is cut off in a record");
    }

    #[test]
    fn a_perspective_envelope_names_its_art_and_leaves_the_next_record_aligned() {
        let square = [[0.0, 0.0], [90.0, 10.0], [90.0, 70.0], [0.0, 80.0]];
        let five = [[0.0, 0.0], [50.0, -5.0], [90.0, 10.0], [90.0, 70.0], [0.0, 80.0]];
        for (parent, art) in [(5, 6), (0x1_0F00, 6), (0x1_0F00, 0x1_0F01)] {
            for (nodes, at, corners, plain) in [
                (&square[..], [0, 1, 2, 3], Some(square), true),
                (&five[..], [0, 2, 3, 4], Some(square), false),
                (&square[..], [0, 1, 2, 4], None, true),
                (&square[..], [u32::MAX, 1, 2, 3], None, true),
                (&square[..0], [0, 1, 2, 3], None, false),
            ] {
                let mut bytes = crate::synth::perspective(parent, art, nodes, at);
                bytes.extend_from_slice(&[0, 0, 0, 7]);
                let mut cursor = Cur::new(&bytes);
                let mut ctx = Ctx { c: &mut cursor, version: 9, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
                let Ok(Rec::Perspective(read)) = read_one(&mut ctx, "PerspectiveEnvelope") else { panic!("{parent} {at:?}") };
                assert_eq!((read.art, read.corners, read.plain), (art, corners, plain), "{parent} {at:?}");
                assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })), "{parent} {at:?}");
            }
        }
    }

    #[test]
    fn a_version_8_perspective_envelope_ends_after_the_room_for_more_nodes() {
        let mut bytes = crate::synth::perspective(5, 6, &[[0.0, 0.0], [90.0, 10.0], [90.0, 70.0], [0.0, 80.0]], [0, 1, 2, 3]);
        // The first number says how many nodes there is room for: two more than the four.
        bytes[1] += 2;
        bytes.extend_from_slice(&[0x5A; 2 * 27]);
        bytes.extend_from_slice(&[0, 0, 0, 7]);
        let mut cursor = Cur::new(&bytes);
        let mut ctx = Ctx { c: &mut cursor, version: 8, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
        assert!(matches!(read_one(&mut ctx, "PerspectiveEnvelope"), Ok(Rec::Perspective(read)) if read.plain && read.corners.is_some()));
        assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })));
    }

    #[test]
    fn a_perspective_envelope_with_a_bent_side_is_not_plain() {
        let mut bytes = crate::synth::perspective(5, 6, &[[0.0, 0.0], [90.0, 10.0], [90.0, 70.0], [0.0, 80.0]], [0, 1, 2, 3]);
        // The last eight bytes are the outgoing handle of the last node. It moves 20 pt to the right.
        let at = bytes.len() - 8;
        bytes[at + 1] = 20;
        let mut cursor = Cur::new(&bytes);
        let mut ctx = Ctx { c: &mut cursor, version: 9, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
        assert!(matches!(read_one(&mut ctx, "PerspectiveEnvelope"), Ok(Rec::Perspective(read)) if !read.plain && read.corners.is_some()));
    }

    #[test]
    fn a_blend_with_extended_ids_leaves_the_next_record_aligned() {
        for (parent, lists) in [(5, [6, 7, 8]), (0x1_0F00, [0x1_0F01, 7, 0x1_0F02])] {
            for paths in [None, Some(0), Some(1), Some(102)] {
                let name = if paths.is_some() { "MultiBlend" } else { "NewBlend" };
                let mut bytes = crate::synth::blend(parent, lists, paths, (3, [25.0, 75.0]));
                bytes.extend_from_slice(&[0, 0, 0, 7]);
                let mut cursor = Cur::new(&bytes);
                let mut ctx = Ctx { c: &mut cursor, version: 9, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
                let Ok(Rec::Blend { lists: read, steps }) = read_one(&mut ctx, name) else { panic!("{parent} {paths:?}") };
                assert_eq!((read, steps), (lists, Some(3)), "{parent} {paths:?}");
                assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })), "{parent} {paths:?}");
            }
        }
    }

    #[test]
    fn a_blend_has_a_step_count_only_when_its_steps_are_evenly_spaced() {
        for (steps, range, expected) in [
            // The percentages of 13 steps as FreeHand writes them, a little more than a fourteenth.
            (13, [f64::from(0x0007_2495) / 65536.0, f64::from(0x005C_DB6B) / 65536.0], Some(13)),
            (1, [50.0, 50.0], Some(1)),
            (1000, [100.0 / 1001.0, 100_000.0 / 1001.0], Some(1000)),
            // The range starts late, ends early, or belongs to another number of steps.
            (3, [40.0, 75.0], None),
            (3, [25.0, 60.0], None),
            (4, [25.0, 75.0], None),
            // More steps than a live blend takes, or none.
            (1001, [100.0 / 1002.0, 100_100.0 / 1002.0], None),
            (0, [100.0, 0.0], None),
            (u32::MAX, [0.0, 100.0], None),
        ] {
            let bytes = crate::synth::blend(5, [6, 7, 8], None, (steps, range));
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 9, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            let Ok(Rec::Blend { steps: read, .. }) = read_one(&mut ctx, "NewBlend") else { panic!("{steps} {range:?}") };
            assert_eq!(read, expected, "{steps} {range:?}");
        }
    }

    #[test]
    fn path_text_line_info_leaves_the_next_record_readable() {
        for version in 8..=11 {
            for rows in [0, 2, 5] {
                assert!(matches!(read_then_holder("PathTextLineInfo", crate::synth::path_text_line_info(rows), version), Rec::None));
            }
        }
        let mut cursor = Cur::new(&[0xFF, 0xFF, 0, 2, 0, 5, 0, 0]);
        let mut ctx = Ctx { c: &mut cursor, version: 8, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
        let error = read_one(&mut ctx, "PathTextLineInfo").unwrap_err().to_string();
        assert_eq!(error, "the FreeHand file is cut off in a record", "more rows than the file");
    }

    #[test]
    fn a_version_10_block_with_an_escaped_first_id_keeps_the_layer_list() {
        for first in [&[0, 7][..], &[0xff, 0xff, 0xf0, 0x00]] {
            let mut bytes = first.to_vec();
            for id in 2..=22u16 {
                bytes.extend_from_slice(&id.to_be_bytes());
            }
            bytes.extend_from_slice(&[0; 5]);
            bytes.extend_from_slice(&[0, 0, 0, 7]);
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 10, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            assert!(matches!(read_one(&mut ctx, "Block"), Ok(Rec::Block { layers: 6 })), "{first:?}");
            assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { parent: 0, value: 7 })), "{first:?}");
        }
    }

    #[test]
    fn a_record_of_unknown_size_names_its_content() {
        for (name, version, content) in [
            ("TextEffs", 11, "text effects"),
            ("ContourFill", 9, "a contour gradient"),
            ("ContourFill", 11, "a contour gradient"),
            ("NewContourFill", 9, "a contour gradient"),
            ("NewContourFill", 10, "a contour gradient"),
            ("Other", 11, "a record whose size is not known"),
        ] {
            let bytes = [0; 128];
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            let error = read_one(&mut ctx, name).unwrap_err().to_string();
            assert!(error.starts_with(&format!("the FreeHand file has {content}")), "{name}: {error}");
        }
    }
    #[test]
    fn a_data_record_too_short_for_its_piece_is_refused_before_the_piece_is_read() {
        // Eight bytes in a record of `blocks` 4-byte blocks.
        for (blocks, end) in [(0, 6), (1, 6), (2, 14), (3, 18)] {
            let mut bytes = vec![0, blocks, 0, 0, 0, 8];
            bytes.extend([7; 12]);
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 8, limits: &Limits::default(), nodes: 0, arrow_nodes: 0, items: 0 };
            match read_one(&mut ctx, "Data") {
                Ok(Rec::Data(piece)) => assert!(blocks >= 2 && piece.bytes() == [7; 8], "{blocks} blocks"),
                Ok(other) => panic!("{blocks} blocks: {other:?}"),
                Err(e) => assert!(blocks < 2 && e.to_string() == "the FreeHand file is cut off in a record", "{blocks} blocks: {e}"),
            }
            assert_eq!(cursor.pos, end, "{blocks} blocks");
        }
    }
    #[test]
    fn mx_fill_markers_leave_their_holders_and_next_record_aligned() {
        let types = ["CharacterFill", "AttributeHolder", "ContentFill", "AttributeHolder", "AttributeHolder"].map(std::rc::Rc::<str>::from);
        let mut cursor = Cur::new(&[0, 0, 0, 1, 0, 0, 0, 3, 0, 2, 0, 4]);
        let limits = Limits::default();
        let records = parse(&mut cursor, &types, 11, &limits, Room::new(&limits)).unwrap();
        assert!(matches!(
            records.as_slice(),
            [Rec::None, Rec::Holder { parent: 0, value: 1 }, Rec::None, Rec::Holder { parent: 0, value: 3 }, Rec::Holder { parent: 2, value: 4 }]
        ));
        assert_eq!(cursor.remaining(), 0);
    }
    /// The stops of a gradient are charged for the bytes they take, which is more than a property does.
    #[test]
    fn gradient_stops_are_charged_for_their_size() {
        // Three stops: a color id, a position and four unread bytes each.
        let mut bytes = vec![0, 3, 0, 0];
        bytes.extend([0; 3 * (2 + 4 + 4)]);
        let types = [std::rc::Rc::<str>::from("MultiColorList")];
        let needed = (size_of::<Rec>() + 3 * size_of::<(u32, f64)>()) as u64;
        let read = |unasked| {
            let limits = Limits { unasked, more_memory: |_| false, ..Limits::default() };
            parse(&mut Cur::new(&bytes), &types, 11, &limits, Room::new(&limits)).map(|records| match records.as_slice() {
                [Rec::Stops(stops)] => stops.len(),
                other => panic!("{other:?}"),
            })
        };
        assert_eq!((read(needed), read(needed - 1)), (Ok(3), Err(crate::no_memory())));
    }

    #[test]
    fn text_payload_limit_preserves_the_next_record_when_accepted() {
        let bytes = [0, 2, 0, 4, 0, 65, 0, 66, 0, 67, 0, 68, 0, 0, 0, 7];
        for max_string in [2, 8] {
            let limits = Limits { max_string, ..Limits::default() };
            let mut cursor = Cur::new(&bytes);
            let mut ctx = Ctx { c: &mut cursor, version: 11, limits: &limits, nodes: 0, arrow_nodes: 0, items: 0 };
            if max_string < 8 {
                assert!(text_blok(&mut ctx).is_err());
            } else {
                assert_eq!(text_blok(&mut ctx).unwrap(), "ABCD");
                assert!(matches!(read_one(&mut ctx, "AttributeHolder"), Ok(Rec::Holder { value: 7, .. })));
            }
        }
    }
}
