//! LEADER and MULTILEADER entities: their lines and arrowheads, and a multileader's text or block.
//!
//! The structure of a MULTILEADER, a leader's hook line and a multileader's dogleg follow the notes
//! at <https://atlight.github.io/formats/dxf-leader.html>.

use std::collections::HashSet;

use craft_dxf::Tag;
use craft_dxf::model::mleader::{LeaderRoot, MLeader};
use craft_dxf::model::{self, EntityRecord};
use craft_geom::{Affine, Point, Vec2};
use kurbo::BezPath;

use super::curve;
use super::entity::{Converter, Geom, InsertItem, Item, Lines, Lw, Props, Shade, TextBack, TextItem, line, multiline, multiline_as, polygon};
use super::reader::point;
use super::refs::{Attribute, AttributeDisplay, NO_ARROW, Refs, stored_width};

const SHORT_LEADERS: &str = "leaders without two different points are left out";
const NO_TEXT_WIDTH: &str = "leaders whose text gives no width come in without the line along it";
const LEADER_BOXES: &str = "boxes around the text of leaders are left out";
const ARROW_BLOCKS: &str = "leaders whose arrowhead block is missing come in with a filled arrow";
const LONG_ARROW_BLOCKS: &str = "leaders whose arrowhead block has a name longer than 1,024 bytes come in with a filled arrow";
const LEADER_BREAKS: &str = "breaks in multileader lines are drawn through";
const LINE_LOOKS: &str = "multileader lines with a look of their own take their multileader's";
const LEADER_BLOCKS: &str = "multileaders whose block is missing come in without it";
const LONG_LEADER_BLOCKS: &str = "multileaders whose block has a name longer than 1,024 bytes come in without it";
const LEADER_ATTRIBS: &str = "attributes of multileaders that their block doesn't define are left out";
const CONSTANT_ATTRIBS: &str = "values that multileaders give the constant attributes of their block are left out: the block shows its own";
const LEADER_TOLERANCES: &str = "the tolerances of multileaders are left out";
const TEXT_FRAMES: &str = "frames around multileader text are left out";
const TEXT_UNDERLINES: &str = "lines under multileader text are left out";
const MANY_LEADER_ATTRIBS: &str = "the blocks of multileaders are limited to 100,000 attributes in all for each 64 MB of the drawing";
// The limits of `MLeader::read`.
const MANY_LEADER_POINTS: &str = "multileaders are limited to 256 leaders, 4,096 lines and 100,000 points each";
const MANY_LEADER_VALUES: &str = "multileaders are limited to 4,096 attribute values each";

/// The most attributes the blocks of all the multileaders of one chunk of a drawing have together: each
/// copies its definition.
const MAX_LEADER_ATTRIBS: usize = if cfg!(test) { 1_000 } else { 100_000 };

/// The width of the filled arrowhead over its length.
const ARROW_WIDTH: f64 = 1.0 / 3.0;
/// The arrowhead blocks that the line runs through to its tip, in upper case.
const LINE_TO_TIP: [&str; 5] = ["_ARCHTICK", "_OBLIQUE", "_DOTSMALL", "_SMALL", "_INTEGRAL"];

/// What a leader's lines end in.
enum Head {
    None,
    /// The closed filled arrow. `instead`: the warning to give when it is drawn instead of a block
    /// that the drawing does not define or whose name is too long.
    Filled {
        instead: Option<&'static str>,
    },
    /// A block (upper case) with its tip at the origin, pointing along x, one unit long.
    Block(String),
}

impl Head {
    /// The arrowhead of block record `handle`: the filled arrow when none is named, or `refs` does
    /// not have it.
    fn new(refs: &Refs, handle: Option<u64>) -> Self {
        let Some(handle) = handle else { return Self::Filled { instead: None } };
        match refs.blocks.get(&handle) {
            Some(name) if name == NO_ARROW => Self::None,
            Some(name) => Self::Block(name.clone()),
            None => Self::Filled { instead: Some(if refs.long_blocks.contains(&handle) { LONG_ARROW_BLOCKS } else { ARROW_BLOCKS }) },
        }
    }

    /// Does the line stop at the back of the arrowhead?
    fn covers_line(&self) -> bool {
        match self {
            Self::None => false,
            Self::Filled { .. } => true,
            Self::Block(name) => !LINE_TO_TIP.contains(&name.as_str()),
        }
    }
}

/// The lines of one entity, with their arrowheads.
struct Lead {
    head: Head,
    /// The arrowhead's length (0: none).
    size: f64,
    spline: bool,
    lines: BezPath,
    filled: BezPath,
    cells: Vec<Affine>,
}

impl Lead {
    fn new(head: Head, size: f64, spline: bool) -> Self {
        let size = if size > 0.0 && size.is_finite() { size } else { 0.0 };
        Self { head, size, spline, lines: BezPath::new(), filled: BezPath::new(), cells: vec![] }
    }

    /// Add the line through `pts`, then straight to `hook`, its arrowhead at the first point; false
    /// when `pts` are all one point. An arrowhead longer than half the first segment is not drawn.
    fn add(&mut self, mut pts: Vec<Point>, hook: Option<Point>) -> bool {
        pts.dedup();
        let [tip, next, ..] = pts[..] else { return false };
        let back = next - tip;
        let length = back.hypot();
        if self.size > 0.0 && self.size * 2.0 <= length {
            let place = Affine::translate(tip.to_vec2()) * Affine::rotate((-back).atan2()) * Affine::scale(self.size);
            match self.head {
                Head::None => {}
                Head::Filled { .. } => {
                    let corners = [(0.0, 0.0), (-1.0, ARROW_WIDTH / 2.0), (-1.0, -ARROW_WIDTH / 2.0)];
                    self.filled.extend(polygon(&corners.map(|c| place * Point::from(c))));
                }
                Head::Block(_) => self.cells.push(place),
            }
            if self.head.covers_line()
                && let Some(first) = pts.first_mut()
            {
                *first = tip + back * (self.size / length);
            }
        }
        if self.spline
            && let Some(mut bp) = curve::through(&pts, false)
        {
            if let Some(hook) = hook {
                bp.line_to(hook);
            }
            self.lines.extend(bp);
        } else {
            pts.extend(hook);
            line(&mut self.lines, &pts, false);
        }
        true
    }

    /// The warning to give when a filled arrow is drawn instead of a block.
    fn missed_block(&self) -> Option<&'static str> {
        let Head::Filled { instead } = self.head else { return None };
        instead.filter(|_| !self.filled.elements().is_empty())
    }

    /// The lines, in `linetype` when that names one, then the arrowheads.
    fn items(self, props: &Props, linetype: Option<&String>) -> Vec<Item> {
        let mut out = vec![];
        if !self.lines.elements().is_empty() {
            let mut line = Item::new(props, Geom::Path { bp: self.lines, fill: false, width: 0.0 });
            // "By block" is the entity's own.
            if let Some(name) = linetype.filter(|name| *name != "BYBLOCK") {
                line.props.linetype.clone_from(name);
            }
            out.push(line);
        }
        if !self.filled.elements().is_empty() {
            out.push(Item::new(props, Geom::Shaded { bp: self.filled, shade: Shade::Solid }));
        }
        if let Head::Block(block) = self.head
            && !self.cells.is_empty()
        {
            out.push(Item::new(props, Geom::Insert(InsertItem { block, cells: self.cells, attribs: vec![] })));
        }
        out
    }
}

/// `own` in `color` and `lineweight`, unless they are "by block": those are the entity's own.
fn line_props(own: &Props, color: model::Color, lineweight: model::Lineweight) -> Props {
    let lineweight = match lineweight {
        model::Lineweight::ByBlock => own.lineweight,
        set => Lw::from(set),
    };
    Props { color: own.color.of_part(color), lineweight, ..own.clone() }
}

impl Converter {
    /// Leader `l`, styled by its dimension style and the variables the entity overrides. Its text
    /// is an entity of its own.
    pub(super) fn leader(&mut self, l: &model::Leader, e: &EntityRecord<'_>, own: &Props) -> Vec<Item> {
        let refs = self.refs.clone();
        let mut dim = refs.dim(&l.style);
        for (name, tag) in model::objects::dim_overrides(e.tags) {
            dim.set(name, tag);
        }
        // Group 77 colors a leader whose style's color is "by block". Only a color index counts:
        // converted DWG drawings always store "by layer" (256) there.
        if dim.color == model::Color::ByBlock
            && let Some(index @ 1..=255) = e.groups().i(77)
        {
            dim.color = model::Color::from_index(index);
        }
        let pts: Vec<Point> = l.vertices.iter().map(|p| point(*p)).collect();
        // A gap below 0 asks for a box around the text, wherever that sits. A block's text on a hidden
        // layer is never drawn, so it has no box.
        if l.annotation_type == 0
            && dim.gap.is_some_and(|gap| gap < 0.0)
            && let Some(layer) = l.annotation.and_then(|h| refs.leader_text_layer(h))
            && (!self.in_block || self.shows_in_block(layer))
        {
            self.warn(LEADER_BOXES);
        }
        let mut hook = None;
        // The hook line under (or over) the text, which the file does not store.
        let g = e.groups();
        if l.annotation_type == 0
            && dim.position.is_some_and(|p| p != 0)
            && g.i_or(75, 1) != 0
            && pts.len() > 1
            && let Some(last) = pts.last().copied()
        {
            // A DWG of 2010 or later doesn't store the text's width with the leader.
            let text_width = stored_width(&g, 41).or_else(|| refs.text_width(l.annotation?));
            if let Some(text_width) = text_width {
                let along = g.point_opt(211).map_or(Vec2::new(1.0, 0.0), |p| point(p).to_vec2());
                // Files use 1 for against the direction, the reverse of the group's description
                // (https://atlight.github.io/formats/dxf-leader.html).
                let along = if g.i(74) == Some(1) { -along } else { along };
                hook = Some(last + along * (dim.scaled(dim.gap).abs() + text_width));
            } else {
                self.warn(NO_TEXT_WIDTH);
            }
        }
        let head = if l.arrow { Head::new(&refs, dim.block) } else { Head::None };
        let mut lead = Lead::new(head, dim.scaled(dim.arrow), l.spline);
        if !lead.add(pts, hook) {
            self.warn(SHORT_LEADERS);
        }
        if let Some(w) = lead.missed_block() {
            self.warn(w);
        }
        lead.items(&line_props(own, dim.color, dim.lineweight), dim.linetype.and_then(|h| refs.linetypes.get(&h)))
    }

    /// Multileader `m`: its lines and arrowheads, then its text or block. The entity stores its
    /// whole look, so its style is not needed.
    pub(super) fn mleader(&mut self, m: &MLeader, e: &EntityRecord<'_>, own: &Props) -> Vec<Item> {
        let refs = self.refs.clone();
        let more = More::read(e.tags);
        let mut out = vec![];
        // 0: no lines, 1: straight, 2: splines.
        let kind = m.leader_type.unwrap_or(1);
        if kind != 0 {
            if more.line_looks {
                self.warn(LINE_LOOKS);
            }
            if more.breaks {
                self.warn(LEADER_BREAKS);
            }
            // A leader or line past the limits takes its points with it.
            if more.points > m.roots.iter().flat_map(|r| &r.lines).map(Vec::len).sum::<usize>() {
                self.warn(MANY_LEADER_POINTS);
            }
            let size = m.context_arrow_size.or(m.arrow_size).unwrap_or(0.0);
            let mut lead = Lead::new(Head::new(&refs, more.arrow), size, kind == 2);
            for root in &m.roots {
                for pts in root_lines(m, root, kind == 1) {
                    if !lead.add(pts, None) {
                        self.warn(SHORT_LEADERS);
                    }
                }
            }
            if let Some(w) = lead.missed_block() {
                self.warn(w);
            }
            out = lead.items(&line_props(own, more.line_color, more.lineweight), more.linetype.and_then(|h| refs.linetypes.get(&h)));
        }
        match m.content_type {
            Some(2) => out.extend(self.leader_text(m, &more, &refs, own)),
            Some(1) => out.extend(self.leader_block(m, &more, &refs, own)),
            // A file that leaves the type out has one content or the other.
            None if m.has_block == Some(true) => out.extend(self.leader_block(m, &more, &refs, own)),
            None => out.extend(self.leader_text(m, &more, &refs, own)),
            Some(3) => self.warn(LEADER_TOLERANCES),
            Some(_) => {}
        }
        out
    }

    /// The text of multileader `m`.
    fn leader_text(&mut self, m: &MLeader, more: &More, refs: &Refs, own: &Props) -> Option<Item> {
        if m.has_text == Some(false) {
            return None;
        }
        let along = m.text_direction.map(|d| point(d).to_vec2()).filter(|d| d.hypot() > 0.0);
        let lines = Lines {
            height: m.text_height.unwrap_or(0.0),
            spacing: m.line_spacing.unwrap_or(1.0),
            // As a multiline text's attachment point: 1 left, 2 center and 3 right hang from it.
            attach: m.text_alignment.filter(|a| (1..=9).contains(a)).unwrap_or(1),
            at: point(m.text_location?),
            angle: along.map(|d| d.atan2()).or(m.text_rotation).unwrap_or(0.0),
            style: m.context_text_style.or(m.text_style).and_then(|h| refs.styles.get(&h)).map_or("STANDARD", String::as_str),
            // Stored before the content's scale, unlike the height.
            column: m.text_width.unwrap_or(0.0) * more.scale.filter(|s| *s > 0.0).unwrap_or(1.0),
        };
        let text = multiline(&more.text, &lines)?;
        if more.frame {
            self.warn(TEXT_FRAMES);
        }
        self.note_back(TextBack { fill: more.fill, frame: false }, &own.layer);
        if m.leader_type != Some(0) && m.roots.iter().any(|r| underlined(m, r, along.unwrap_or(Vec2::from_angle(lines.angle)))) {
            self.warn(TEXT_UNDERLINES);
        }
        Some(Item::new(&Props { color: own.color.of_part(more.text_color), ..own.clone() }, Geom::Text(text)))
    }

    /// The block of multileader `m`, with the text of its attributes.
    fn leader_block(&mut self, m: &MLeader, more: &More, refs: &Refs, own: &Props) -> Option<Item> {
        let record = m.context_block.or(m.block);
        let block = record.and_then(|h| refs.blocks.get(&h));
        let (Some(block), Some(at)) = (block, m.block_location.or(m.base).map(point)) else {
            self.warn(if record.is_some_and(|h| refs.long_blocks.contains(&h)) { LONG_LEADER_BLOCKS } else { LEADER_BLOCKS });
            return None;
        };
        let [sx, sy, _] = m.context_block_scale.or(m.block_scale).unwrap_or([1.0; 3]);
        if sx.abs() < 1e-12 || sy.abs() < 1e-12 {
            return None;
        }
        let turn = m.context_block_rotation.or(m.block_rotation).unwrap_or(0.0);
        let cell = Affine::translate(at.to_vec2()) * Affine::rotate(turn) * Affine::scale_non_uniform(sx, sy);
        if more.values > m.attribs.len() {
            self.warn(MANY_LEADER_VALUES);
        }
        let mut attribs = vec![];
        let mut seen = HashSet::new();
        // Where the drawing shows no attributes, there is nothing to place or report.
        let values: &[(u64, String)] = if self.attributes == AttributeDisplay::Off { &[] } else { m.attribs.as_slice() };
        for (handle, value) in values {
            let def = match refs.attributes.get(handle) {
                Some(Attribute::Value(def)) if *def.block == **block => def,
                Some(Attribute::Hidden) => continue,
                Some(Attribute::Constant(owner, constant)) if **owner == **block => {
                    let own = [super::text::plain(value), super::text::mtext(value).0];
                    if !value.trim().is_empty() && !own.contains(&constant.text) && self.shows_constant(constant) {
                        self.warn(CONSTANT_ATTRIBS);
                    }
                    continue;
                }
                _ => {
                    self.warn(LEADER_ATTRIBS);
                    continue;
                }
            };
            // As an insert's attributes.
            if !self.attributes.shows(def.flags) || !self.shows_with(&def.props.layer, &own.layer) {
                continue;
            }
            let set = match &def.multiline {
                Some(m) => multiline_as(m, value),
                None => Some(TextItem { text: super::text::plain(value), ..def.text.clone() }).filter(|t| !t.text.trim().is_empty()),
            };
            let Some(set) = set.filter(|_| seen.insert(*handle)) else { continue };
            if self.leader_attribs >= self.chunks.count(MAX_LEADER_ATTRIBS) {
                self.warn(MANY_LEADER_ATTRIBS);
                break;
            }
            self.leader_attribs += 1;
            self.note_back(def.back, &own.layer);
            let xf = cell * Affine::translate(-def.base.to_vec2()) * set.xf;
            attribs.extend(self.attribute(&def.props, TextItem { xf, ..set }));
        }
        let props = Props { color: own.color.of_part(more.block_color), ..own.clone() };
        Some(Item::new(&props, Geom::Insert(InsertItem { block: block.clone(), cells: vec![cell], attribs })))
    }
}

/// The points of each line of `root`, from its arrowhead to the content. `straight` lines end in
/// the dogleg, drawn once: from the landing towards the content. Where it is not drawn, the lines
/// run to its far end instead of the landing.
///
/// A group 291 of 0 on the entity turns the dogleg off (`DogLegged`, <https://help.autodesk.com/cloudhelp/2015/ENU/AutoCAD-ActiveX/files/GUID-D178C870-993B-4A19-8906-9A0CAFF3373E.htm>).
/// Group 290 does not.
fn root_lines(m: &MLeader, root: &LeaderRoot, straight: bool) -> impl Iterator<Item = Vec<Point>> {
    let along = root.direction.map_or(Vec2::ZERO, |d| point(d).to_vec2());
    let length = along.hypot();
    let reach = if length > 0.0 { along * (root.dogleg.or(m.dogleg).unwrap_or(0.0) / length) } else { Vec2::ZERO };
    let landing = root.landing.map(point);
    let end = landing.map(|p| p + reach);
    let dogleg = straight && m.dogleg_on != Some(false) && reach != Vec2::ZERO;
    // A line without points of its own shows nothing.
    root.lines.iter().filter(|vertices| !vertices.is_empty()).enumerate().map(move |(i, vertices)| {
        let tail = if dogleg { [landing, end.filter(|_| i == 0)] } else { [end, None] };
        vertices.iter().map(|p| point(*p)).chain(tail.into_iter().flatten()).collect()
    })
}

/// Does the attachment of the text on the side of `root` underline it (5, 6 and 8)? `along`: the
/// text's direction.
fn underlined(m: &MLeader, root: &LeaderRoot, along: Vec2) -> bool {
    let from_left = root.direction.is_some_and(|d| point(d).to_vec2().dot(along) > 0.0);
    let side = if from_left { m.context_left_attachment.or(m.left_attachment) } else { m.context_right_attachment.or(m.right_attachment) };
    !root.lines.is_empty() && matches!(side, Some(5 | 6 | 8))
}

/// The groups of a MULTILEADER that `MLeader` does not keep.
#[derive(Default)]
struct More {
    /// Group 304 of the context: the text as written, so that its codes are read once.
    text: String,
    /// Group 342: the arrowhead's block record.
    arrow: Option<u64>,
    /// Group 341: the lines' linetype record.
    linetype: Option<u64>,
    /// Groups 91 and 171: the lines' color and lineweight.
    line_color: model::Color,
    lineweight: model::Lineweight,
    /// Group 40 of the context: the scale of the content.
    scale: Option<f64>,
    /// Groups 90 and 93 of the context.
    text_color: model::Color,
    block_color: model::Color,
    /// Group 292.
    frame: bool,
    /// Group 292 of the context: a fill behind the text. Group 291 only says which color it has
    /// (<https://help.autodesk.com/cloudhelp/2015/ENU/AutoCAD-DXF/files/GUID-EC56D0DE-026D-46AB-87B1-9692393B0C22.htm>).
    fill: bool,
    /// A line has breaks (group 11 of a line, 12 of a leader).
    breaks: bool,
    /// A line overrides the look of the entity: group 93 of the line, or an arrowhead of its own.
    line_looks: bool,
    /// Group 345, one for each group 94 (the index of a line): the arrowheads of single lines.
    line_arrows: Vec<Option<u64>>,
    /// How many points the lines have in the file: `MLeader` keeps up to its limits.
    points: usize,
    /// How many attribute values (group 302) the file has, each after its definition (group 330).
    values: usize,
    /// A definition waits for its value.
    defined: bool,
}

/// The part of a MULTILEADER a group belongs to: the parts use the same codes.
#[derive(Clone, Copy)]
enum Part {
    Entity,
    Context,
    Leader,
    Line,
}

impl More {
    fn read(tags: &[Tag]) -> Self {
        let by_block = model::Color::ByBlock;
        let mut m =
            More { line_color: by_block, text_color: by_block, block_color: by_block, lineweight: model::Lineweight::ByBlock, ..More::default() };
        let opens = |t: &Tag, s: &str| t.str_ref().is_some_and(|v| v.trim_start().starts_with(s));
        // As `MLeader::read`: after the `AcDbMLeader` marker or, without one, the last marker.
        let marker = |t: &Tag| t.code == 100 && t.str_ref().is_some_and(|s| s.trim() == "AcDbMLeader");
        let start = tags.iter().position(marker).or_else(|| tags.iter().rposition(|t| t.code == 100)).map_or(0, |i| i + 1);
        let mut part = Part::Entity;
        for t in tags.iter().skip(start) {
            part = match (part, t.code) {
                (Part::Entity, 300) if opens(t, "CONTEXT_DATA") => Part::Context,
                (Part::Context, 302) if opens(t, "LEADER") => Part::Leader,
                (Part::Leader, 304) if opens(t, "LEADER_LINE") => Part::Line,
                (Part::Line, 305) => Part::Leader,
                (Part::Leader | Part::Line, 303) => Part::Context,
                (Part::Context | Part::Leader | Part::Line, 301) => Part::Entity,
                (part, code) => {
                    m.take(part, code, t);
                    part
                }
            };
        }
        m.line_looks |= m.line_arrows.iter().any(|arrow| *arrow != m.arrow);
        m
    }

    fn take(&mut self, part: Part, code: i32, t: &Tag) {
        match (part, code) {
            (Part::Entity, 91) => self.line_color = raw_color(t.i64()),
            (Part::Entity, 330) => self.defined = model::parse_handle(&t.str()).is_some_and(|h| h != 0),
            (Part::Entity, 302) => self.values += usize::from(std::mem::take(&mut self.defined)),
            (Part::Entity, 171) => self.lineweight = model::Lineweight::from_dxf(t.i64()),
            (Part::Entity, 292) => self.frame = t.i64() != 0,
            (Part::Entity, 341) => self.linetype = model::parse_handle(&t.str()),
            (Part::Entity, 342) => self.arrow = model::parse_handle(&t.str()).filter(|h| *h != 0),
            (Part::Entity, 345) => self.line_arrows.push(model::parse_handle(&t.str()).filter(|h| *h != 0)),
            (Part::Context, 40) => self.scale = Some(t.f64()),
            (Part::Context, 90) => self.text_color = raw_color(t.i64()),
            (Part::Context, 93) => self.block_color = raw_color(t.i64()),
            (Part::Context, 304) => self.text = t.str(),
            (Part::Context, 292) => self.fill = t.i64() != 0,
            (Part::Line, 10) => self.points += 1,
            (Part::Line, 93) => self.line_looks |= t.i64() != 0,
            (Part::Line, 11) | (Part::Leader, 12) => self.breaks = true,
            _ => {}
        }
    }
}

/// A color as a MULTILEADER stores it: 32 bits, the kind in the top byte and the value below.
fn raw_color(v: i64) -> model::Color {
    match (v >> 24) & 0xff {
        0xc0 => model::Color::ByLayer,
        0xc2 => model::Color::from_true(v),
        0xc3 => model::Color::from_index(v & 0xffff),
        _ => model::Color::ByBlock,
    }
}
