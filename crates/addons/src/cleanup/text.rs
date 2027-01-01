//! The pieces of split type: joining them, and the line breaks inside them.

use craft_geom::{Affine, Point, Vec2};
use vectorcraft_doc::{CharStyle, Document, Justify, Node, NodeId, NodeKind, ParaStyle, RubySpan, TextKind, TextObject, TextRun};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_text::{FontDb, TextLayout, edit};

/// Most text objects one command takes.
const MAX_TEXTS: usize = 10_000;
/// How far (pt) a glyph Combine Point Text sets may land from where it was.
const TOLERANCE: f64 = 0.01;
/// Tracking Combine Point Text may give a character (thousandths of an em).
const TRACKING: std::ops::RangeInclusive<f64> = -1000.0..=10000.0;

/// The type objects under `roots` (inside groups and layers, not live art). When `named`, every one
/// not on a locked artboard, locked and hidden ones (and ones in a locked or hidden group or layer)
/// included; else only those that can be edited.
pub fn texts_under(d: &Document, roots: &[NodeId], named: bool) -> Result<Vec<NodeId>> {
    fn visit(n: &Node, out: &mut Vec<NodeId>) {
        match &n.kind {
            NodeKind::Text(_) => out.push(n.id),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| visit(c, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    roots.iter().filter_map(|id| d.node(*id)).for_each(|n| visit(n, &mut out));
    if named {
        let locks = d.locked_artboards();
        out.retain(|id| !locks.holds_id(*id));
    } else {
        let editable = d.editable();
        out.retain(|id| editable(*id));
    }
    out.dedup();
    if out.len() > MAX_TEXTS {
        return Err(EngineError::Other("Too many type objects to change at once".into()));
    }
    Ok(out)
}

/// Type object `id` of `d`, if it is one.
pub fn text_of(d: &Document, id: NodeId) -> Option<&TextObject> {
    match &d.node(id)?.kind {
        NodeKind::Text(t) => Some(t),
        _ => None,
    }
}

/// `t` laid out with the app's fonts.
pub fn layout(t: &TextObject) -> TextLayout {
    vectorcraft_text::layout(FontDb::global(), t)
}

/// Where the layout draws the character at `byte` (the one it starts in): its glyph's pen position.
fn glyph_at(lay: &TextLayout, byte: usize) -> Option<Point> {
    let start = lay.glyphs.iter().filter(|g| g.len > 0 && g.byte <= byte).map(|g| g.byte).max()?;
    lay.glyphs.iter().find(|g| g.len > 0 && g.byte == start).map(|g| g.origin)
}

/// The pen position of the glyph that starts at `byte`, if one does.
pub fn glyph_starting(lay: &TextLayout, byte: usize) -> Option<Point> {
    lay.glyphs.iter().find(|g| g.len > 0 && g.byte == byte).map(|g| g.origin)
}

/// The first glyph of line `l`, in text order.
fn line_start(lay: &TextLayout, l: usize) -> Option<Point> {
    let line = lay.lines.get(l)?;
    let g = lay.glyphs.get(line.glyph_start..line.glyph_end)?.iter().filter(|g| g.len > 0).min_by_key(|g| g.byte)?;
    Some(g.origin)
}

/// `a..b` of `text` without the white space at its ends; None when nothing else is left.
fn trimmed(text: &str, a: usize, b: usize) -> Option<(usize, usize)> {
    let s = text.get(a..b)?;
    let start = a + (s.len() - s.trim_start().len());
    let end = a + s.trim_end().len();
    (start < end).then_some((start, end))
}

/// Paragraph alignment as point type keeps it: justified lines align to their side.
fn point_justify(j: Justify) -> Justify {
    match j {
        Justify::JustifyLeft | Justify::JustifyAll => Justify::Left,
        Justify::JustifyCenter => Justify::Center,
        Justify::JustifyRight => Justify::Right,
        j => j,
    }
}

/// The pieces that type is cut into.
#[derive(Clone, Copy, PartialEq)]
pub enum By {
    Lines,
    Paragraphs,
    Words,
    Glyphs,
}

/// A type object being cut into point type pieces: its text as drawn (Shrink Text to Fit's sizes
/// taken in) and its layout.
pub struct Source {
    t: TextObject,
    lay: TextLayout,
    pub text: String,
}

impl Source {
    /// Horizontal point or area type that isn't threaded (`threaded` false) and whose text all
    /// fits; None otherwise.
    pub fn of(d: &Document, id: NodeId, threaded: bool) -> Option<Self> {
        let t = text_of(d, id)?;
        if t.vertical || matches!(t.kind, TextKind::OnPath { .. }) || threaded {
            return None;
        }
        let lay = layout(t);
        // Text left out of a frame would be lost with it.
        if lay.overflow {
            return None;
        }
        let t = if (lay.fit_scale - 1.0).abs() > 1e-9 { vectorcraft_text::scaled(t, lay.fit_scale) } else { t.clone() };
        Some(Self { text: t.plain_text(), t, lay })
    }

    /// The byte ranges of the pieces `by` cuts the text into.
    pub fn ranges(&self, by: By) -> Vec<(usize, usize)> {
        let text = &self.text;
        match by {
            By::Paragraphs => {
                let mut out = vec![];
                let mut a = 0;
                for (i, _) in text.match_indices('\n') {
                    out.push((a, i));
                    a = i + 1;
                }
                out.push((a, text.len()));
                out
            }
            By::Lines => self.lay.lines.iter().map(|l| (l.start, l.end)).collect(),
            By::Words => {
                let mut out = vec![];
                for l in &self.lay.lines {
                    let Some(s) = text.get(l.start..l.end) else { continue };
                    let mut word: Option<usize> = None;
                    for (i, c) in s.char_indices() {
                        match (c.is_whitespace(), word) {
                            (true, Some(w)) => {
                                out.push((l.start + w, l.start + i));
                                word = None;
                            }
                            (false, None) => word = Some(i),
                            _ => {}
                        }
                    }
                    if let Some(w) = word {
                        out.push((l.start + w, l.end));
                    }
                }
                out
            }
            By::Glyphs => {
                // One piece per cluster (a ligature's characters stay together).
                let mut clusters = std::collections::BTreeMap::new();
                for g in self.lay.glyphs.iter().filter(|g| g.len > 0) {
                    let end = clusters.entry(g.byte).or_insert(g.byte + g.len);
                    *end = (*end).max(g.byte + g.len);
                }
                clusters.into_iter().collect()
            }
        }
    }

    /// Point type holding bytes `a..b` (white space at its ends left out) where they were drawn.
    /// Lines the layout wrapped end in a forced line break; `lists` keeps bulleted paragraphs'
    /// bullets where the piece starts its paragraph, and `hyphens` the hyphens of words the layout
    /// broke.
    pub fn piece(&self, (a, b): (usize, usize), lists: bool, hyphens: bool) -> Option<TextObject> {
        let (a, b) = trimmed(&self.text, a, b)?;
        let mut p = TextObject::point(Point::ZERO, "", CharStyle::default());
        p.runs = edit::slice_runs(&self.t.runs, a, b);
        p.xf = self.t.xf;
        p.optical_margin = self.t.optical_margin;
        p.system_layout = self.t.system_layout;
        p.fractional_widths = self.t.fractional_widths;
        p.whole_width = self.t.whole_width;
        p.ruby =
            self.t.ruby.iter().filter(|r| a <= r.start && r.end <= b).map(|r| RubySpan { start: r.start - a, end: r.end - a, ..r.clone() }).collect();
        // The paragraphs it holds, with their styles; the first keeps its bullet only from its start.
        let starts_para = self.text.get(..a).is_some_and(|s| s.rsplit('\n').next().is_some_and(|line| line.trim().is_empty()));
        let styles = self.t.paragraph_styles();
        let mut paras: Vec<ParaStyle> = styles.get(self.t.paragraphs_in(a, b))?.to_vec();
        for (i, para) in paras.iter_mut().enumerate() {
            para.justify = point_justify(para.justify);
            if !(lists && (i > 0 || starts_para) && para.list.as_ref().is_some_and(|l| l.number.is_none())) {
                para.list = None;
            }
        }
        p.set_paragraph_styles(paras);
        // A piece ending inside a hyphenated word takes the hyphen drawn there.
        if hyphens && self.lay.hyphenated_at(b) {
            edit::replace_range(&mut p.runs, b - a, b - a, "-");
            edit::clear_hyphen_spacing(&mut p.runs, b - a);
            p.ruby_after_replace(b - a, b - a, 1);
        }
        // Lines the layout wrapped end in a forced line break, in place of the spaces they ended in.
        let mut wraps = vec![];
        for next in self.lay.lines.iter().skip(1).filter(|l| a < l.start && l.start < b) {
            let content = self.text.get(..next.start)?.trim_end_matches([' ', '\t']);
            // A line that ends in a break of its own keeps it.
            if !content.ends_with(['\n', '\u{2028}']) {
                let hyphen = hyphens && self.lay.hyphenated_at(next.start);
                wraps.push((content.len().max(a) - a, next.start - a, if hyphen { "-\u{2028}" } else { "\u{2028}" }));
            }
        }
        for &(s, e, line_break) in wraps.iter().rev() {
            edit::replace_range(&mut p.runs, s, e, line_break);
            if line_break.starts_with('-') {
                edit::clear_hyphen_spacing(&mut p.runs, s);
            }
            p.ruby_after_replace(s, e, line_break.len());
        }
        self.place(&mut p, a)?;
        Some(p)
    }

    /// Move `p` (cut from byte `a`) so the glyph of its first character lands where it was drawn.
    /// A piece of several lines that starts inside a left-aligned line takes a first-line indent,
    /// so its later lines stay where they were too. The pattern tiles and placed gradients of its
    /// characters, which are in the object's space, stay where they were drawn.
    fn place(&self, p: &mut TextObject, a: usize) -> Option<()> {
        let lay = layout(p);
        let mut shift: Vec2 = glyph_at(&self.lay, a)? - glyph_at(&lay, 0)?;
        let first = self.lay.lines.iter().rposition(|l| l.start <= a);
        if let (Some(now), Some(was)) = (line_start(&lay, 1), first.and_then(|l| line_start(&self.lay, l + 1))) {
            let off = was.x - (now.x + shift.x);
            let left = match p.para.justify {
                Justify::Left => true,
                Justify::Auto => lay.lines.first().is_some_and(|l| !l.para_rtl),
                _ => false,
            };
            if left && off.abs() > 1e-6 {
                p.edit_paras(Some(0..1), |para| para.first_line_indent -= off);
                shift.x += off;
            }
        }
        p.xf = self.t.xf * Affine::translate(shift);
        p.runs.iter_mut().for_each(|r| r.style.transform_placed_paints(Affine::translate(-shift)));
        Some(())
    }
}

/// One piece of point type Combine Point Text takes: its text with its object's scale taken into
/// its characters, and where it starts and ends along its line in the frame of its turn and shear.
pub struct Piece {
    pub id: NodeId,
    pub t: TextObject,
    /// Whether the object and every group and layer above it are visible, and whether they are all
    /// unlocked.
    state: (bool, bool),
    /// The object's turn and shear (`xf` without its move).
    pub turn: [f64; 4],
    /// Where its first character's glyph starts on its baseline, in that frame.
    pub at: Point,
    /// Its first character's pen position in its own text space.
    pub pen: Point,
    /// Where its last glyph ends along the line, in that frame.
    pub end: f64,
    /// Its first character's size.
    pub size: f64,
    /// Each character's pen position from the first's (byte, x), as it lays out alone.
    pens: Vec<(usize, f64)>,
}

impl Piece {
    pub fn of(d: &Document, id: NodeId) -> std::result::Result<Option<(Self, &Node)>, &'static str> {
        let Some(node) = d.node(id) else { return Ok(None) };
        let NodeKind::Text(t) = &node.kind else { return Ok(None) };
        let text = t.plain_text();
        if t.vertical || !matches!(t.kind, TextKind::Point) || text.trim().is_empty() || text.contains(['\n', '\u{2028}']) {
            return Ok(None);
        }
        let mut t = (**t).clone();
        t.try_scale_text_attributes_to_join()?;
        Ok(Self::from_scaled(d, id, t).map(|piece| (piece, node)))
    }

    fn from_scaled(d: &Document, id: NodeId, t: TextObject) -> Option<Self> {
        t.style_scale()?;
        let lay = layout(&t);
        let line = lay.lines.first().filter(|l| !l.rtl && lay.lines.len() == 1)?;
        let first = glyph_at(&lay, 0)?;
        // The first glyph of each cluster (a mark drawn over it shares its byte).
        let mut seen = std::collections::HashSet::new();
        let pens = lay.glyphs.iter().filter(|g| g.len > 0 && seen.insert(g.byte)).map(|g| (g.byte, g.origin.x - first.x)).collect();
        let end = lay.glyphs.iter().map(|g| g.origin.x + g.advance).fold(first.x, f64::max) - first.x;
        let [a, b, c, dd, _, _] = t.xf.as_coeffs();
        let turn = Affine::new([a, b, c, dd, 0.0, 0.0]);
        let at = turn.inverse() * (t.xf * Point::new(first.x, line.baseline));
        let size = t.runs.first()?.style.size;
        if !(at.x.is_finite() && at.y.is_finite() && size > 0.0) {
            return None;
        }
        let state = d.ancestry(id)?.iter().filter_map(|i| d.node(*i)).fold((true, true), |(v, u), n| (v && n.visible, u && !n.locked));
        Some(Self { id, t, state, turn: [a, b, c, dd], at, pen: first, end: at.x + end, size, pens })
    }

    /// Whether `o` is turned and sheared alike.
    fn turned_like(&self, o: &Piece) -> bool {
        self.turn.iter().zip(&o.turn).all(|(x, y)| (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0))
    }

    /// Whether `o` is turned and sheared alike and has the same `state`.
    pub fn joins(&self, o: &Piece) -> bool {
        self.turned_like(o) && self.state == o.state
    }
}

/// How wide a space of `style` is.
fn space_width(style: &CharStyle) -> f64 {
    let probe = TextObject::point(Point::ZERO, " ", CharStyle { tracking: 0.0, ..style.clone() });
    layout(&probe).glyphs.first().map_or(style.size * 0.25, |g| g.advance)
}

/// Give the pattern tiles and placed gradients of each run the exact places of the run before it
/// where they are within rounding of them, so that runs painted alike become one.
pub fn snap_paints(runs: &mut [TextRun]) {
    for i in 1..runs.len() {
        if let Some([before, run]) = runs.get_mut(i - 1..=i) {
            run.style.snap_placed_paints(&before.style);
        }
    }
}

/// `chain` (pieces left to right on one line) as one point type object whose glyphs land where
/// theirs were, with their pattern tiles and placed gradients, or the index of the first piece that
/// can't join the ones before it so.
pub fn merge(chain: &[&Piece]) -> std::result::Result<TextObject, usize> {
    let Some(first) = chain.first() else { return Err(0) };
    let [a, b, c, d] = first.turn;
    let base = Affine::new([a, b, c, d, 0.0, 0.0]) * Affine::translate(first.at.to_vec2());
    let to_base = base.inverse();
    let mut runs: Vec<TextRun> = vec![];
    // Each piece's first byte, and the byte range of the character before it (whose tracking sets
    // the gap).
    let (mut starts, mut before) = (vec![], vec![]);
    let mut text = String::new();
    for (k, p) in chain.iter().enumerate() {
        if let Some(prev) = k.checked_sub(1).and_then(|i| chain.get(i)) {
            let starts_blank = p.t.plain_text().starts_with(char::is_whitespace);
            let mut last = prev.t.runs.iter().rev().find(|r| !r.text.is_empty()).map(|r| r.style.clone()).unwrap_or_default();
            if !text.ends_with(char::is_whitespace) && !starts_blank && p.at.x - prev.end >= 0.5 * space_width(&last) {
                last.transform_placed_paints(to_base * prev.t.xf);
                runs.push(vectorcraft_doc::TextRun::new(" ", last));
                text.push(' ');
            }
            let c = text.chars().next_back().map_or(1, char::len_utf8);
            before.push((text.len() - c, text.len()));
        }
        starts.push(text.len());
        // Baselines a little apart: the difference is baseline shift (up is positive).
        let shift = first.at.y - p.at.y;
        for r in &p.t.runs {
            let mut r = r.clone();
            r.style.baseline_shift += shift;
            r.style.transform_placed_paints(to_base * p.t.xf);
            text.push_str(&r.text);
            runs.push(r);
        }
    }
    snap_paints(&mut runs);
    let mut m = first.t.clone();
    m.set_all_paras(ParaStyle { justify: Justify::Left, ..first.t.para.clone() });
    m.xf = base;
    m.runs = runs;
    m.ruby.clear();
    // Tracking after the character before each piece, until each lands where it was.
    let targets: Vec<f64> = chain.iter().map(|p| p.at.x - first.at.x).collect();
    let mut lay = layout(&m);
    for _ in 0..4 {
        // A piece whose first character joins the one before it (a ligature) can't keep its place.
        let xs: Vec<f64> = match starts.iter().enumerate().map(|(k, b)| glyph_starting(&lay, *b).map(|g| g.x).ok_or(k)).collect() {
            Ok(xs) => xs,
            Err(k) => return Err(k.max(1)),
        };
        let x0 = xs.first().copied().unwrap_or(0.0);
        let off: Vec<f64> = targets.iter().zip(&xs).map(|(t, x)| t - (x - x0)).collect();
        if off.iter().all(|o| o.abs() <= TOLERANCE * 0.5) {
            break;
        }
        // Moving piece k moves those after it as far.
        for (k, w) in off.windows(2).enumerate() {
            let (delta, Some(&(s, e))) = (w[1] - w[0], before.get(k)) else { continue };
            if delta.abs() > 1e-9 {
                // Thousandths of the em as the Horizontal Scale draws it (`spacing_scale`).
                let vertical = m.vertical;
                edit::style_range(&mut m.runs, s, e, |st| {
                    st.tracking += delta / (st.size * vectorcraft_text::spacing_scale(st, vertical)).max(1e-6) * 1000.0;
                });
                if !TRACKING.contains(&edit::style_at(&m.runs, s).tracking) {
                    return Err(k + 1);
                }
            }
        }
        lay = layout(&m);
    }
    // Every glyph where it was, within the tolerance; else the run ends before the piece that moved.
    let x0 = glyph_starting(&lay, 0).map_or(0.0, |g| g.x);
    for (k, p) in chain.iter().enumerate() {
        let (Some(&start), Some(&target)) = (starts.get(k), targets.get(k)) else { return Err(k.max(1)) };
        let moved = p.pens.iter().any(|(byte, x)| glyph_starting(&lay, start + byte).is_none_or(|g| (g.x - x0 - target - x).abs() > TOLERANCE));
        if moved {
            return Err(k.max(1));
        }
    }
    m.xf = base * Affine::translate((-x0, 0.0));
    m.runs.iter_mut().for_each(|r| r.style.transform_placed_paints(Affine::translate((x0, 0.0))));
    Ok(m)
}

/// The breaks `brk` in bytes `a..b` of `text`, each with whether it becomes a space (it is between
/// two words).
pub fn break_cuts(text: &str, a: usize, b: usize, brk: char) -> Vec<(usize, bool)> {
    let (a, b) = (edit::floor_char(text, a), edit::floor_char(text, b));
    let Some(range) = text.get(a..b) else { return vec![] };
    let mut prev = text.get(..a).and_then(|s| s.chars().next_back());
    let mut cuts = vec![];
    for (i, c) in range.char_indices() {
        let at = a + i;
        if c != brk {
            prev = Some(c);
            continue;
        }
        // The next character left: past the breaks that go too.
        let after = at + c.len_utf8();
        let next = text.get(after..).and_then(|rest| rest.char_indices().find(|(j, n)| *n != brk || after + j >= b).map(|(_, n)| n));
        let space = prev.is_some_and(|p| !p.is_whitespace()) && next.is_some_and(|n| !n.is_whitespace());
        if space {
            prev = Some(' ');
        }
        cuts.push((at, space));
    }
    cuts
}

/// The breaks `brk` in the text of the frames of `story`, read as one text: a break at the end or
/// start of a frame between words of the frames on either side becomes a space. Each frame comes
/// with its own breaks, at its own bytes, its locked and hidden frames included.
pub fn story_cuts(d: &Document, story: &[NodeId], brk: char) -> Vec<(NodeId, Vec<(usize, bool)>)> {
    let texts: Vec<(NodeId, String)> = story.iter().filter_map(|id| Some((*id, text_of(d, *id)?.plain_text()))).collect();
    let joined: String = texts.iter().map(|(_, t)| t.as_str()).collect();
    // The breaks in story order, handed to the frames in one pass.
    let mut cuts = break_cuts(&joined, 0, joined.len(), brk).into_iter().peekable();
    let mut out = vec![];
    let mut start = 0;
    for (id, text) in texts {
        let end = start + text.len();
        let mut own = vec![];
        while let Some((at, space)) = cuts.next_if(|(at, _)| *at < end) {
            own.push((at - start, space));
        }
        out.push((id, own));
        start = end;
    }
    out
}
