//! Vertical type in fonts with horizontal writing. A file draws a column of it glyph by glyph: a character in
//! the form its font has for vertical type is read as vertical type, and every other one as level type of one
//! character. These pieces of a column are one vertical type object again where that object draws the same
//! glyphs in the same places.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use kurbo::{Affine, Point};
use vectorcraft_doc::{CharStyle, Node, NodeId, NodeKind, TextObject, TextRun};
use vectorcraft_text::{FontDb, PositionedGlyph, TextLayout};

use super::{MAX_POINT_RUNS, PageClips, drawn_alike, joinable, part, push_run, same_look};
use crate::import_text::{COLUMN_GAP, COLUMN_SPACE, LineFacts, space_column};

/// The most characters that the one glyph of level type in a column stands for: a character, and the variation
/// selector or the marks after it.
const MAX_CHARACTERS: usize = 4;

/// How far (in ems) from its place in the file a glyph of the joined type may be.
const NEAR: f64 = 0.02;

fn is_vertical(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.vertical)
}

/// `n` as type that may be a piece of a column, with what its line told: vertical type, or level type of one
/// character on its baseline. `None` for type without paint (the text of a scanned page), and for type in a font
/// that is kept with the document for the text of this object alone.
fn member<'a>(n: &'a Node, lines: &'a HashMap<NodeId, LineFacts>) -> Option<(&'a TextObject, &'a LineFacts)> {
    let (t, facts) = part(n, lines)?;
    let first = t.runs.first()?;
    let painted = !first.style.fill.is_none() || first.style.has_stroke() || !n.appearance.items.is_empty();
    let one_character = t.runs.len() == 1 && first.style.baseline_shift == 0.0 && first.text.chars().nth(MAX_CHARACTERS).is_none();
    (painted && t.file_fonts.is_none() && (t.vertical || one_character)).then_some((t, facts))
}

/// How many of `nodes`, from the first on, may be pieces of columns of one look ([`same_look`]). It is 1 when the
/// first one is no such piece.
fn row_length(nodes: &[Arc<Node>], lines: &HashMap<NodeId, LineFacts>) -> usize {
    let Some((head, rest)) = nodes.split_first() else { return 0 };
    let Some((t0, _)) = member(head, lines) else { return 1 };
    1 + rest.iter().take_while(|n| member(n, lines).is_some_and(|(t, _)| same_look(n, t, head, t0))).count()
}

/// Does `g`, a glyph of the layout of the text `plain`, stand for white space that its font draws nothing for?
fn is_blank(g: &PositionedGlyph, plain: &str) -> bool {
    let empty = g.outline.elements().is_empty() && g.image.is_none() && g.colour.is_none();
    empty && plain.get(g.byte..).is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// The glyphs of `laid`, the layout of the text `plain`, other than those of white space that shows nothing
/// ([`is_blank`]).
fn shown<'a>(laid: &'a TextLayout, plain: &'a str) -> impl Iterator<Item = &'a PositionedGlyph> {
    laid.glyphs.iter().filter(move |g| !is_blank(g, plain))
}

/// Are `a` and `b` the same glyph of one font, in one place at one size and angle? `to` is from the space of `b` to
/// that of `a`, whose characters are `size` points.
fn same_glyph(a: &PositionedGlyph, b: &PositionedGlyph, to: Affine, size: f64) -> bool {
    let (at, wanted) = (a.xf, to * b.xf);
    let scale = wanted.determinant().abs().sqrt();
    let alike = at.as_coeffs().iter().zip(wanted.as_coeffs()).take(4).all(|(x, y)| (x - y).abs() <= scale * NEAR);
    (a.font_id, a.gid) == (b.font_id, b.gid) && alike && (at.translation() - wanted.translation()).hypot() <= size * NEAR
}

/// A piece of a column as vertical type.
struct Piece<'a> {
    node: &'a Arc<Node>,
    text: TextObject,
    plain: String,
    laid: TextLayout,
    /// From the top of its first cell to the foot of its last one (points).
    length: f64,
    /// The replacement text that it ends in goes on in the next piece ([`LineFacts::runs_on`]).
    runs_on: bool,
}

impl<'a> Piece<'a> {
    /// The type `t` of `node`. `None` when vertical type sets one of its glyphs on its side, and when `t` is level
    /// type that vertical type doesn't draw as the same one glyph.
    fn of(node: &'a Arc<Node>, t: &TextObject, facts: &LineFacts) -> Option<Self> {
        let db = FontDb::global();
        let mut text = TextObject { vertical: true, ..t.clone() };
        let mut laid = vectorcraft_text::layout(db, &text);
        if !t.vertical {
            if laid.glyphs.first().is_some_and(|g| !g.upright) {
                // Letters and digits stand upright in a column only with this option.
                text.runs.iter_mut().for_each(|r| r.style.standard_vertical_roman = true);
                laid = vectorcraft_text::layout(db, &text);
            }
            let level = vectorcraft_text::layout(db, t);
            let ([upright], [drawn]) = (laid.glyphs.as_slice(), level.glyphs.as_slice()) else { return None };
            let to_level = Affine::translate(drawn.xf * Point::ORIGIN - upright.xf * Point::ORIGIN);
            if !same_glyph(drawn, upright, to_level, t.runs.first()?.style.size) {
                return None;
            }
            text.xf *= to_level;
        }
        if laid.lines.len() != 1 {
            return None;
        }
        let plain = text.plain_text();
        let (mut pen, mut length) = (0.0, None);
        for cluster in laid.glyphs.chunk_by(|a, b| a.byte == b.byte) {
            let first = cluster.first()?;
            if first.upright && !is_blank(first, &plain) {
                length = Some(pen + first.width);
            } else if length.is_none() || !is_blank(first, &plain) {
                return None;
            }
            pen += cluster.iter().map(|g| g.advance).sum::<f64>();
        }
        Some(Self { node, text, plain, length: length?, laid, runs_on: facts.runs_on })
    }
}

/// Pieces one below another on one center line.
struct Column<'a> {
    pieces: Vec<Piece<'a>>,
    /// From the page to the space of the column, whose origin is the middle of the top of the first cell and whose
    /// y axis goes down.
    from_page: Affine,
    /// The size of its characters (points).
    size: f64,
    /// How far down its last cell ends.
    foot: f64,
    /// How many runs its pieces have together.
    runs: usize,
}

impl<'a> Column<'a> {
    fn new(head: Piece<'a>) -> Self {
        Self {
            from_page: head.text.xf.inverse(),
            size: head.text.first_style().size,
            foot: head.length,
            runs: head.text.runs.len(),
            pieces: vec![head],
        }
    }

    /// The middle of the top of the first cell of `piece`.
    fn start(&self, piece: &Piece<'_>) -> Point {
        self.from_page * (piece.text.xf * Point::ORIGIN)
    }

    /// Does `piece` go on with the column: on its center line, and as far below its last cell as the next glyph of
    /// a column may be ([`COLUMN_GAP`])?
    fn takes(&self, piece: &Piece<'_>) -> bool {
        let start = self.start(piece);
        start.x.abs() <= self.size * NEAR
            && COLUMN_GAP.contains(&((start.y - self.foot) / self.size))
            && self.runs + piece.text.runs.len() <= MAX_POINT_RUNS
    }

    fn push(&mut self, piece: Piece<'a>) {
        self.foot = self.start(&piece).y + piece.length;
        self.runs += piece.text.runs.len();
        self.pieces.push(piece);
    }

    /// The column as one type object. `None` when the nodes of its pieces are all vertical type or all level type,
    /// and when one object isn't drawn as they are.
    fn joined(&self) -> Option<TextObject> {
        let head = self.pieces.first()?;
        let vertical = self.pieces.iter().filter(|piece| is_vertical(piece.node)).count();
        if vertical == 0 || vertical == self.pieces.len() {
            return None;
        }
        let mut runs: Vec<TextRun> = vec![];
        // The bytes of each shown glyph's characters, and how far down the column its origin is.
        let mut glyphs: Vec<(Range<usize>, f64)> = vec![];
        // Where the text of each piece ends, in bytes.
        let mut ends = vec![];
        let (mut end, mut foot, mut runs_on) = (0, 0.0, false);
        for piece in &self.pieces {
            let top = self.start(piece).y;
            let before = runs.last().filter(|last| !runs_on && top - foot > self.size * COLUMN_SPACE && !last.text.ends_with(char::is_whitespace));
            if let Some(style) = before.map(|last| CharStyle { glyph_alternate: None, ..last.style.clone() }) {
                push_run(&mut runs, " ", style);
                end += 1;
            }
            let clusters = piece.laid.glyphs.chunk_by(|a, b| a.byte == b.byte).filter_map(<[_]>::first);
            for g in clusters.filter(|g| !is_blank(g, &piece.plain)) {
                let start = end + g.byte;
                glyphs.push((start..start + g.len, top + (g.xf * Point::ORIGIN).y));
            }
            for r in &piece.text.runs {
                push_run(&mut runs, &r.text, CharStyle { tracking: 0.0, ..r.style.clone() });
            }
            end += piece.plain.len();
            ends.push(end);
            (foot, runs_on) = (top + piece.length, piece.runs_on);
        }
        let first = glyphs.first()?.1;
        glyphs.iter_mut().for_each(|(_, along)| *along -= first);
        let mut t = TextObject { runs, ..head.text.clone() };
        space_column(&mut t, &glyphs, self.foot);
        let laid = vectorcraft_text::layout(FontDb::global(), &t);
        let plain = t.plain_text();
        let mut drawn = shown(&laid, &plain);
        let same = self.pieces.iter().all(|piece| {
            let to = self.from_page * piece.text.xf;
            shown(&piece.laid, &piece.plain).all(|g| drawn.next().is_some_and(|one| same_glyph(one, g, to, self.size)))
        });
        let piece_of = |g: &PositionedGlyph| ends.partition_point(|end| *end <= g.byte);
        let by_piece = laid.glyphs.chunk_by(|a, b| piece_of(a) == piece_of(b));
        (same && drawn.next().is_none() && drawn_alike(head.node, &t, by_piece)).then_some(t)
    }
}

/// The pieces of each column among `nodes` become one vertical type object. A piece's clip to the page (`clips`)
/// goes to that object. `knocked_out`: as in [`super::join_paragraphs`].
/// → by the id of each such object, those of its pieces.
pub(super) fn join_columns(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    knocked_out: &HashSet<NodeId>,
    clips: &mut PageClips,
) -> HashMap<NodeId, Vec<NodeId>> {
    let mut pieces_of = HashMap::new();
    if !nodes.iter().any(|n| is_vertical(n)) {
        return pieces_of;
    }
    let old = std::mem::take(nodes);
    nodes.reserve(old.len());
    let mut rest = old.as_slice();
    while !rest.is_empty() {
        let (row, after) = rest.split_at_checked(row_length(rest, lines)).unwrap_or((rest, &[]));
        rest = after;
        let vertical = row.iter().filter(|n| is_vertical(n)).count();
        if vertical == 0 || vertical == row.len() {
            nodes.extend_from_slice(row);
            continue;
        }
        let mut pieces = row.iter().map(|n| (n, member(n, lines).and_then(|(t, facts)| Piece::of(n, t, facts)))).peekable();
        while let Some((node, piece)) = pieces.next() {
            let Some(piece) = piece else {
                nodes.push(node.clone());
                continue;
            };
            let mut joins = joinable(node, lines, knocked_out);
            let mut column = Column::new(piece);
            while let Some((_, Some(next))) = pieces.next_if(|(n, next)| next.as_ref().is_some_and(|next| column.takes(next)) && joins(n)) {
                column.push(next);
            }
            let Some(text) = column.joined() else {
                nodes.extend(column.pieces.iter().map(|piece| piece.node.clone()));
                continue;
            };
            let mut head = node.clone();
            Arc::make_mut(&mut head).kind = NodeKind::Text(Box::new(text));
            column.pieces.iter().skip(1).for_each(|piece| clips.join(piece.node.id, head.id));
            pieces_of.insert(head.id, column.pieces.iter().map(|piece| piece.node.id).collect());
            nodes.push(head);
        }
    }
    pieces_of
}
