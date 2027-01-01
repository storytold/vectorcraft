use super::breaking::lowered;
use super::flow::flow;
use super::region::Region;
use super::{
    Affine, Ctx, FirstBaselineMeasure, LineInfo, Mojikumi, Punct, Range, Rect, SGlyph, Tcy, TextLayout, TextObject, VerticalAlign, continues_cluster,
    is_cjk, punct,
};

/// `v` as the nearest multiple of `unit`, the point that whole-point advances are counted in. With a
/// unit other than 1 pt both numbers hold the noise of a scale, so a half is told to a billionth.
pub(super) fn in_whole(v: f64, unit: f64) -> f64 {
    if unit == 1.0 {
        return v.round();
    }
    let count = ((v / unit * 1e9).round() / 1e9).round() * unit;
    if count.is_finite() { count } else { v }
}

/// System Layout on or Fractional Widths off: each character that takes space advances by a whole
/// number of points, at least one, so small type does not collapse onto itself. A zero advance (a
/// tate-chu-yoko continuation, a zero-width mark) stays zero. Right to left, a cluster with manual
/// kerning moves by the difference the kerning makes to its rounded advance, so the rounding
/// changes the space before the next character in reading order and not the space after the one
/// before it. Each side of the Insert Aki is rounded to whole points on its own and added to the
/// rounded advance, so justification keeps it at that width. The points are `unit` long in text
/// space ([`TextObject::whole_widths`]).
pub(super) fn whole_character_widths(glyphs: &mut [SGlyph], unit: f64) {
    let whole = |adv: f64| if adv.is_finite() && adv > 0.0 { in_whole(adv, unit).max(unit) } else { adv };
    let points = |aki: f64| if aki.is_finite() { in_whole(aki, unit) } else { 0.0 };
    for cluster in glyphs.chunk_by_mut(|a, b| continues_cluster(Some(a), Some(b))) {
        // The cluster's last glyph carries the manual kerning and the Insert Aki in its advance.
        let (adv, shift) = cluster.last().map_or((0.0, 0.0), |g| (g.adv - g.aki, g.kern_shift - g.aki_shift));
        let rounded_shift = Some(whole(adv) - whole(adv - shift)).filter(|s| s.is_finite()).unwrap_or(shift);
        // Recenter the rotated cluster and account for each rounded pen position.
        let extra = |g: &SGlyph| whole(g.adv - g.aki) - (g.adv - g.aki);
        let center = if cluster.first().is_some_and(|g| g.turn.is_some()) { cluster.iter().map(extra).sum::<f64>() * 0.5 } else { 0.0 };
        let mut moved = 0.0;
        for g in cluster {
            if let Some(mut t) = g.turn {
                let delta = extra(g);
                t.cell += center - moved;
                t.width += delta;
                g.turn = Some(t);
                moved += delta;
            }
            // The space before the character and the space after it are each rounded.
            let aki_shift = points(g.aki_shift);
            let aki = if g.aki == 0.0 { 0.0 } else { aki_shift + points(g.aki - g.aki_shift) };
            g.adv = whole(g.adv - g.aki) + aki;
            g.kern_shift = if shift != 0.0 { rounded_shift } else { g.kern_shift - g.aki_shift } + aki_shift;
            g.aki = aki;
            g.aki_shift = aki_shift;
        }
    }
}

/// Tate-chu-yoko: a horizontal block one em of the column long, squeezed to the em when wider.
///
/// Automatic: a run of two or three half-width digits (`10`月, `100`年). A single digit and a
/// longer number (`2026`) stay on their side.
///
/// Manual (Character panel menu › Tate-chu-yoko): any characters marked `tateChuYoko`, including
/// one character, letters and numbers longer than three digits. Tabs keep their paragraph stops,
/// and forced line breaks end blocks. Marked characters are taken
/// before the automatic digit rule. A marked block moves by the Tate-chu-yoko Settings Up/Down
/// and Left/Right of its first character; an automatic block does not move.
/// <https://helpx.adobe.com/illustrator/using/formatting-asian-characters.html>
///
/// With `whole` (System Layout on or Fractional Widths off), each side of a block's Insert Aki is
/// set in whole points ([`whole_character_widths`]).
pub(super) fn tate_chu_yoko(g: &mut [SGlyph], whole: Option<f64>, style: impl Fn(&SGlyph) -> TcyStyle) {
    let manual: Vec<bool> = g.iter().map(|gl| !matches!(gl.ch, '\u{2028}' | '\t') && style(gl).marked).collect();
    // Digits marked Warichu are stacked with their block, not set across the column.
    let digits: Vec<bool> = g.iter().map(|gl| gl.inline.is_none() && gl.ch.is_ascii_digit() && !style(gl).warichu).collect();
    let mut i = 0;
    while i < g.len() {
        if manual.get(i).copied().unwrap_or(false) {
            let mut end = i + 1;
            while manual.get(end).copied().unwrap_or(false) {
                end += 1;
            }
            let first = style(&g[i]);
            place_tcy_block(&mut g[i..end], first.size, (first.up, first.right), whole);
            i = end;
            continue;
        }
        if !digits.get(i).copied().unwrap_or(false) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while digits.get(end).copied().unwrap_or(false) && !manual.get(end).copied().unwrap_or(false) {
            end += 1;
        }
        if (2..=3).contains(&(end - i)) {
            let em = style(&g[i]).size;
            place_tcy_block(&mut g[i..end], em, (0.0, 0.0), whole);
        }
        i = end;
    }
}

/// What [`tate_chu_yoko`] reads from a glyph's character style: its size, whether it is marked
/// Tate-chu-yoko, its Tate-chu-yoko Settings Up/Down and Left/Right in points, and whether it is
/// set as warichu (marked Warichu, and not on a path).
pub(super) struct TcyStyle {
    pub size: f64,
    pub marked: bool,
    pub up: f64,
    pub right: f64,
    pub warichu: bool,
}

/// Lay `g` across one em of the column, moved by `(up, right)` points. The first glyph takes the
/// em; the rest share its cell. The Insert Aki of the block's first character is space above and
/// below the block, and the Insert Aki of its other characters is left out: the block is set
/// down the column that much further, and its last glyph carries the space in its advance. With
/// `whole`, the space above and the space below are each rounded to whole points.
fn place_tcy_block(g: &mut [SGlyph], em: f64, (up, right): (f64, f64), whole: Option<f64>) {
    let Some(first) = g.first() else { return };
    let (byte, before) = (first.byte, first.aki_shift);
    let aki: f64 = g.iter().filter(|gl| gl.byte == byte).map(|gl| gl.aki).sum();
    let points = |v: f64| match whole {
        None => v,
        Some(unit) if v.is_finite() => in_whole(v, unit),
        Some(_) => 0.0,
    };
    let (before, aki) = (points(before), points(before) + points(aki - before));
    let width: f64 = g.iter().map(|gl| gl.adv - gl.aki).sum();
    let squeeze = if width > em && width > 0.0 { em / width } else { 1.0 };
    let last = g.len() - 1;
    let mut ink = 0.0;
    for (k, gl) in g.iter_mut().enumerate() {
        let adv = gl.adv - gl.aki;
        gl.tcy = Some(Tcy { pen: if k == 0 { 0.0 } else { em }, ink, width, squeeze, up: up - before, right });
        gl.kern_shift -= gl.aki_shift;
        gl.aki_shift = 0.0;
        gl.aki = if k == last { aki } else { 0.0 };
        gl.adv = if k == 0 { em } else { 0.0 } + gl.aki;
        ink += adv;
    }
}

/// Half an em of `g`'s size when it is full-width Japanese punctuation of kind `kind` (its
/// advance an em, give or take a tenth), the space that mojikumi can take off. Not inside a
/// tate-chu-yoko or warichu block, which is set as one piece. In `vertical` type the em is the one
/// the glyph's length down the column is measured in ([`em_along`]).
pub(super) fn punct_half(g: &SGlyph, kind: Punct, vertical: bool) -> Option<f64> {
    // A glyph Proportional Metrics re-spaced has no empty half left to take off (#966).
    if punct(g.ch)? != kind || g.tcy.is_some() || g.wari.is_some() || g.proportional {
        return None;
    }
    let em = g.face.units_per_em();
    ((g.face.advance(g.gid) - em).abs() <= em * 0.1).then(|| 0.5 * em_along(g, vertical))
}

/// A quarter em of `g`'s size when it is a full-width Japanese middle dot (・, its advance an em,
/// give or take a tenth): the space on each side of the dot that a Mojikumi set can take off, in
/// the em [`punct_half`] takes in `vertical` type. Not inside a tate-chu-yoko or warichu block, as
/// there.
pub(super) fn dot_quarter(g: &SGlyph, vertical: bool) -> Option<f64> {
    if g.ch != '・' || g.tcy.is_some() || g.wari.is_some() || g.proportional {
        return None;
    }
    let em = g.face.units_per_em();
    ((g.face.advance(g.gid) - em).abs() <= em * 0.1).then(|| 0.25 * em_along(g, vertical))
}

/// `g`'s em along the line, which Mojikumi's half widths and a push-in measure in: at its
/// Horizontal Scale, or at its Vertical Scale when it stands upright in `vertical` type, where that
/// scale sets its length down the column ([`upright_cell`]). A tate-chu-yoko glyph is set across
/// the column.
pub(super) fn em_along(g: &SGlyph, vertical: bool) -> f64 {
    let down_the_column = vertical && g.tcy.is_none() && stands_upright(g);
    g.face.units_per_em() * if down_the_column { g.sy } else { g.sx }
}

/// What a paragraph's Mojikumi set does to its characters. None, YakumonoHankaku,
/// GyomatsuYakumonoHankaku, GyomatsuYakumonoZenkaku and YakumonoZenkaku follow VectorCraft's own
/// spacing rules, built on the help page's one-line description of each set
/// (<https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/use-mojikumi-for-japanese-text-composition.html>).
/// GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi and BetaGumi also space the pairs of characters
/// inside a line ([`Mojikumi::pair_spacing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct MojikumiRules {
    /// Consecutive punctuation shares one half-em space ([`compress_punctuation`]).
    pub share: bool,
    /// Every opening and closing bracket, comma and full stop is set half width, and a middle dot
    /// loses the quarter em on each side of it ([`halve_punctuation`]).
    pub half: bool,
    /// An opening bracket starting a line is set flush with the line's start.
    pub flush_start: bool,
    /// A closing bracket, comma or full stop ending a line is set half width.
    pub half_end: bool,
    /// With `half_end`, the mark keeps its full width on a line that has room for it.
    pub full_end: bool,
    /// A middle dot ending a line loses the quarter em after it.
    pub dot_end: bool,
    /// Whether the space between Japanese and Latin text can be removed at a line's end.
    pub wakan: bool,
}

impl MojikumiRules {
    pub(super) fn of(set: Mojikumi) -> Self {
        let none = Self::default();
        match set {
            Mojikumi::None | Mojikumi::YakumonoZenkaku => none,
            Mojikumi::LineEndHalf => Self { share: true, flush_start: true, half_end: true, ..none },
            Mojikumi::YakumonoHankaku | Mojikumi::TsumeGumi => Self { half: true, ..none },
            Mojikumi::GyomatsuYakumonoHankaku => Self { flush_start: true, half_end: true, dot_end: true, ..none },
            Mojikumi::GyomatsuYakumonoZenkaku => none,
            Mojikumi::GyomatsuYakumonoZenkakuOrHankaku | Mojikumi::BetaGumi => Self { flush_start: true, half_end: true, full_end: true, ..none },
        }
    }

    /// The rules of a line with room for its last mark at full width; `None` when the set has one
    /// width for a mark ending a line.
    pub(super) fn with_full_end(self) -> Option<Self> {
        (self.half_end && self.full_end).then_some(Self { half_end: false, ..self })
    }

    /// The rules a line's end follows: a right-to-left line keeps its punctuation's width there
    /// and only loses the space between Japanese and Latin text.
    pub(super) fn at_line_end(self, rtl: bool) -> Self {
        if rtl { Self { half_end: false, dot_end: false, ..self } } else { self }
    }

    /// Whether a line ending at some character can be set narrower than its characters' advances.
    pub(super) fn trims_line_end(&self) -> bool {
        self.half_end || self.dot_end || self.wakan
    }
}

/// YakumonoHankaku and TsumeGumi: every full-width opening bracket loses the half-em space before
/// it, every closing bracket, comma and full stop the half-em space after it, and every middle dot
/// a quarter em on each side. Returns which glyphs lost the space after them (a line ending in one
/// takes nothing more off). `vertical`: the type is vertical ([`punct_half`]).
pub(super) fn halve_punctuation(sg: &mut [SGlyph], vertical: bool) -> Vec<bool> {
    let mut lost_after = vec![false; sg.len()];
    for (g, lost) in sg.iter_mut().zip(lost_after.iter_mut()) {
        if let Some(h) = punct_half(g, Punct::Closing, vertical) {
            g.adv -= h;
            *lost = true;
        } else if let Some(h) = punct_half(g, Punct::Opening, vertical) {
            g.adv -= h;
            g.lead += h;
        } else if let Some(q) = dot_quarter(g, vertical) {
            g.adv -= 2.0 * q;
            g.lead += q;
            *lost = true;
        }
    }
    lost_after
}

/// Mojikumi (JLREQ 3.1.4): consecutive punctuation shares one half-em space. A closing bracket,
/// comma or full stop followed by punctuation loses the space after it; an opening bracket after
/// another loses the space before it. Returns which glyphs lost the space after them (a line
/// ending in one takes nothing more off). `vertical`: the type is vertical ([`punct_half`]).
pub(super) fn compress_punctuation(sg: &mut [SGlyph], vertical: bool) -> Vec<bool> {
    let mut lost_after = vec![false; sg.len()];
    for j in 1..sg.len() {
        let (before, after) = sg.split_at_mut(j);
        let (Some(a), Some(b)) = (before.last_mut(), after.first_mut()) else { continue };
        if punct(b.ch).is_none() {
            continue;
        }
        if let Some(h) = punct_half(a, Punct::Closing, vertical) {
            a.adv -= h;
            if let Some(l) = lost_after.get_mut(j - 1) {
                *l = true;
            }
        } else if punct(a.ch) == Some(Punct::Opening)
            && let Some(h) = punct_half(b, Punct::Opening, vertical)
        {
            b.adv -= h;
            b.lead += h;
        }
    }
    lost_after
}

/// A Japanese character for the space next to Latin text: kana and kanji (and full-width
/// letters, and the iteration and abbreviation marks 々 〆 〇), not punctuation or symbols, nor
/// Hangul (Korean sets a word space instead).
pub(super) fn is_japanese_letter(c: char) -> bool {
    if matches!(c, '々' | '〆' | '〇') {
        return true;
    }
    is_cjk(c)
        && !matches!(
            c as u32,
            0x3000..=0x303F | 0x3130..=0x318F | 0xAC00..=0xD7AF | 0xFF01..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65 | 0xFFA0..=0xFFDC
        )
        && c != '・'
        && punct(c).is_none()
}

impl TextLayout {
    /// Whether a Mojikumi set can set type laid out as this layout differently from Mojikumi
    /// None: `text`, the type's plain text, or one of the layout's list markers holds Japanese
    /// punctuation, a middle dot or a Japanese letter, the only characters the sets space. When it
    /// holds none of them, the type lays out the same with any set.
    pub fn mojikumi_applies(&self, text: &str) -> bool {
        let spaced = |c: char| punct(c).is_some() || c == '・' || is_japanese_letter(c);
        text.chars().any(spaced) || self.markers.iter().any(|m| m.text.chars().any(spaced))
    }
}

/// A Latin letter or digit (or another script's letter), set proportionally.
fn is_latin_letter(c: char) -> bool {
    c.is_alphanumeric() && !is_cjk(c)
}

/// Add paragraph `para`'s Mojikumi spacing at Japanese–Latin boundaries. Return the advance
/// added after each glyph so a line break can remove the gap.
pub(super) fn space_japanese_and_latin(sg: &mut [SGlyph], para: &vectorcraft_doc::ParaStyle) -> Vec<f64> {
    let (letter, digit) = (para.mojikumi_roman_spacing(), para.mojikumi_digit_spacing());
    let latin_spacing = |c: char| if c.is_numeric() { digit } else { letter };
    let mut added = vec![0.0; sg.len()];
    for j in 1..sg.len() {
        let (before, after) = sg.split_at_mut(j);
        let (Some(a), Some(b)) = (before.last_mut(), after.first()) else { continue };
        if a.tcy.is_some() || b.tcy.is_some() || a.wari.is_some() || b.wari.is_some() {
            continue;
        }
        let (japanese, spacing) = if is_japanese_letter(a.ch) && is_latin_letter(b.ch) {
            (&*a, latin_spacing(b.ch).0)
        } else if is_latin_letter(a.ch) && is_japanese_letter(b.ch) {
            (b, latin_spacing(a.ch).1)
        } else {
            continue;
        };
        let aki = (f64::from(spacing) / 1000.0) * japanese.spacing_em;
        a.adv += aki;
        added[j - 1] = aki;
    }
    added
}

/// The size of `g`'s em, in points. A warichu glyph has the em of the line its block sits in.
pub(super) fn glyph_em(g: &SGlyph) -> f64 {
    g.wari.map_or(g.face.units_per_em() * g.sy, |w| w.em)
}

/// How far up (line space) Character Alignment `a` moves glyph `g` on a line whose largest em is
/// `line_em`: the glyph's em box top, centre or bottom onto the line's (the em box running from
/// its centre less half an em to its centre plus half an em above the baseline), or its ICF's top
/// or bottom (the em box's less the face's [`crate::IcfMargins`]; across a vertical line, its
/// right and left). Nothing on the Roman baseline, or for the line's largest characters.
///
/// An inline graphic has its run's em (whatever its scale): it counts as one of the line's
/// largest characters only when its run's size is, and moves with the text of its run (its art
/// stays centred on that text's cap height).
pub(super) fn align_shift(g: &SGlyph, a: vectorcraft_doc::CharAlign, line_em: f64, vertical: bool) -> f64 {
    em_shift(g, align_share(g, a, vertical), line_em)
}

/// How far up a glyph `g` that moves `share` ([`align_share`]) of the difference goes on a line whose
/// largest em is `line_em`.
pub(super) fn em_shift(g: &SGlyph, share: f64, line_em: f64) -> f64 {
    if share == 0.0 { 0.0 } else { share * (line_em - glyph_em(g)).max(0.0) }
}

/// The part of the difference between the line's largest em and its own that Character Alignment `a`
/// moves glyph `g` up by ([`align_shift`]).
pub(super) fn align_share(g: &SGlyph, a: vectorcraft_doc::CharAlign, vertical: bool) -> f64 {
    use vectorcraft_doc::CharAlign;
    let icf = || g.face.icf_margins();
    let k = match a {
        CharAlign::RomanBaseline => return 0.0,
        CharAlign::EmBoxTop => 0.5,
        CharAlign::EmBoxCenter => 0.0,
        CharAlign::EmBoxBottom => -0.5,
        CharAlign::IcfTop => 0.5 - if vertical { icf().right } else { icf().top },
        CharAlign::IcfBottom => -0.5 + if vertical { icf().left } else { icf().bottom },
    };
    g.face.ideographic_centre() + k
}

/// The length an upright glyph takes down the column before tracking and justification: its
/// vertical advance (the font's vertical metrics), else its advance, at least one em
/// ([`upright_extent`]), at its Vertical Scale, which draws the glyph's height down the column.
pub(super) fn upright_cell(g: &SGlyph) -> f64 {
    upright_extent(g).0 * g.sy
}

/// An upright glyph's cell in font units, as [`upright_cell`] and [`upright_centre`] place it before
/// its size: (its length down the column, the height of its top above the baseline). From the
/// font's vertical metrics, else at least one em long, centred on the ideographic em box.
pub(super) fn upright_extent(g: &SGlyph) -> (f64, f64) {
    match g.face.vertical_glyph(g.gid) {
        Some((advance, origin)) => (advance, origin),
        None => {
            let em = g.face.units_per_em();
            let cell = g.face.advance(g.gid).max(em);
            (cell, EM_CENTER * em + cell * 0.5)
        }
    }
}

/// Height above the baseline (line space) of the centre of an upright glyph's `cell`, the point it
/// turns about: from the font's vertical metrics, the cell hanging from the glyph's vertical origin;
/// else the centre of the ideographic em box ([`EM_CENTER`] of the glyph's em at its Vertical Scale).
pub(super) fn upright_centre(g: &SGlyph, cell: f64) -> f64 {
    match g.face.vertical_glyph(g.gid) {
        Some((_, origin)) => origin * g.sy - cell * 0.5,
        None => EM_CENTER * g.face.units_per_em() * g.sy,
    }
}

/// How far down (line space) an upright glyph of a character of size `em` moves once it has turned
/// about its [`upright_centre`], so that the column's centre line runs through it: without vertical
/// metrics that line is [`EM_CENTER`] of `em` above the baseline at any Vertical Scale. Nothing for
/// a glyph with vertical metrics.
pub(super) fn upright_across(g: &SGlyph, em: f64) -> f64 {
    match g.face.vertical_glyph(g.gid) {
        Some(_) => 0.0,
        None => EM_CENTER * (g.face.units_per_em() * g.sy - em),
    }
}

/// Height of the centre of the ideographic em box above the baseline, in ems (the em box runs
/// from 0.12 em below the baseline to 0.88 em above it), for fonts without vertical metrics.
pub(super) const EM_CENTER: f64 = 0.38;

/// A quarter turn clockwise (y down), exact: line space → text space for vertical type.
pub(super) const QUARTER_TURN: Affine = Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);

/// Whether Unicode stands `ch` upright in vertical type (Vertical_Orientation U or Tu). Format
/// controls draw nothing and take no cell.
fn unicode_upright(ch: char) -> bool {
    use icu_properties::{CodePointMapData, props::VerticalOrientation};
    let orientation = CodePointMapData::<VerticalOrientation>::new().get(ch);
    matches!(orientation, VerticalOrientation::Upright | VerticalOrientation::TransformedUpright) && !crate::justify::is_format_control(ch)
}

/// Does the glyph stand upright in vertical type? CJK characters and symbols do (their vertical
/// forms come from the font's `vert` feature), and so does every other character Unicode stands
/// upright ([`unicode_upright`]); Latin letters, digits and other characters lie on their side, and
/// so do inline graphics. Brackets, the long vowel mark and similar marks that need a vertical form
/// lie on their side when the font has none (Unicode's Vertical_Orientation Tr). Fullwidth !/?, the
/// ideographic comma and full stop and the like instead keep the nominal glyph upright (Tu
/// fallback, UAX #50 §3.1): <https://www.unicode.org/reports/tr50/#vo>.
///
/// Standard Vertical Roman Alignment (Character panel menu): a marked Latin letter, digit or other
/// character outside the classes above stands upright instead of lying on its side, except spaces
/// and control characters (they keep their width down the column) and the glyphs of a
/// tate-chu-yoko block, which stays across the column. Format controls take no cell except a
/// soft hyphen drawn at a line break, which may stand upright.
/// <https://helpx.adobe.com/illustrator/using/formatting-asian-characters.html>
pub(super) fn stands_upright(g: &SGlyph) -> bool {
    if g.inline.is_none() && unicode_upright(g.ch) {
        return true;
    }
    // Characters that stand upright though Unicode turns them, among others.
    let c = g.ch as u32;
    let upright = matches!(c,
        0x00A7 | 0x00A9 | 0x00AE | 0x00B1 | 0x00BC..=0x00BE | 0x00D7 | 0x00F7
        | 0x2016 | 0x2020 | 0x2021 | 0x2030 | 0x2031 | 0x203B | 0x203C | 0x2042 | 0x2047..=0x2049 | 0x2051
        | 0x20DD..=0x20E0 | 0x20E2..=0x20E4 | 0x2100..=0x2101 | 0x2103..=0x2109 | 0x210F | 0x2113 | 0x2116 | 0x2117
        | 0x211E..=0x2123 | 0x2125 | 0x2127 | 0x2129 | 0x212E | 0x2135..=0x213F | 0x2145..=0x214A | 0x214C | 0x214D | 0x214F..=0x2189
        | 0x2460..=0x24FF | 0x25A0..=0x27BF | 0x2B12..=0x2B2F | 0x2B50..=0x2B59
        | 0x1100..=0x11FF | 0x2E80..=0x303F | 0x3040..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7FF
        | 0xE000..=0xFAFF | 0xFE10..=0xFE1F | 0xFE30..=0xFE4F | 0xFE50..=0xFE6F | 0xFF00..=0xFFE7
        | 0x1F000..=0x1FAFF | 0x20000..=0x3FFFF);
    if !upright {
        return g.vertical_roman
            && g.tcy.is_none()
            && g.inline.is_none()
            && !g.ch.is_whitespace()
            && !g.ch.is_control()
            && (g.is_soft_hyphen() || !crate::justify::is_format_control(g.ch));
    }
    let needs_vertical_form = matches!(c,
        0x3008..=0x3011 | 0x3014..=0x301F | 0x3030 | 0x30A0 | 0x30FC
        | 0xFE59..=0xFE5E | 0xFF08 | 0xFF09 | 0xFF1A | 0xFF1B | 0xFF3B | 0xFF3D | 0xFF3F | 0xFF5B..=0xFF60 | 0xFFE3);
    // Without a vertical alternate the shaped glyph is the nominal one.
    !needs_vertical_form || g.gid != g.face.glyph_for(g.ch)
}

pub(super) fn finish_bounds(out: &mut TextLayout, runs: usize) -> Option<Rect> {
    let xf = out.line_xf;
    let mut ink: Vec<Option<Rect>> = vec![None; runs];
    let mut b: Option<Rect> = None;
    out.for_each_ink(|run, bounds| {
        b = Some(b.map_or(bounds, |b| b.union(bounds)));
        if let Some(ink) = ink.get_mut(run) {
            *ink = Some(ink.map_or(bounds, |ink| ink.union(bounds)));
        }
    });
    out.run_ink_bounds = ink;
    let glyph_ink = b;
    let mut add = |r: Rect| b = Some(b.map_or(r, |b| b.union(r)));
    if !out.on_path {
        for l in &out.lines {
            add(xf.transform_rect_bbox(Rect::new(l.x0.min(l.x1), l.baseline - l.ascent, l.x0.max(l.x1), l.baseline + l.descent)));
        }
    }
    out.bounds = b.unwrap_or_default();
    glyph_ink
}

/// Space left in each cell after flowing top-aligned: (space above the first line, space below the
/// last line's descent, number of distinct baselines). Cells without lines are `None`. The first
/// line starts at its ascent, or, with `measure` by the letters, at the height that hangs from the
/// top of a cell ([`LineInfo::first_baseline`]).
fn cell_space(out: &TextLayout, regions: &[Region], measure: FirstBaselineMeasure) -> Vec<Option<(f64, f64, usize)>> {
    let height = |l: &LineInfo| match measure {
        FirstBaselineMeasure::Font => l.ascent,
        FirstBaselineMeasure::Letters => l.first_baseline,
    };
    regions
        .iter()
        .enumerate()
        .map(|(ri, r)| {
            let mut top = f64::INFINITY;
            let mut bottom = f64::NEG_INFINITY;
            let mut baselines: Vec<f64> = vec![];
            for l in out.lines.iter().filter(|l| l.region == ri) {
                top = top.min(l.baseline - height(l));
                bottom = bottom.max(l.baseline + l.descent);
                if !baselines.iter().any(|b| (b - l.baseline).abs() < 1e-6) {
                    baselines.push(l.baseline);
                }
            }
            if baselines.is_empty() || !top.is_finite() || !bottom.is_finite() {
                return None;
            }
            // Never negative: a full (or overflowing) cell stays where top alignment put it.
            Some(((top - r.top()).max(0.0), (r.bottom() - bottom).max(0.0), baselines.len()))
        })
        .collect()
}

/// For each line, which of its cell's baselines it is on, counted from the cell's first.
fn baseline_steps(out: &TextLayout, cells: usize) -> Vec<usize> {
    // Each cell's baselines and the lowest of them.
    let mut seen: Vec<(Vec<f64>, f64)> = vec![(vec![], f64::NEG_INFINITY); cells];
    out.lines
        .iter()
        .map(|l| {
            let Some((baselines, lowest)) = seen.get_mut(l.region) else { return 0 };
            // A line below all the others of its cell is on a baseline of its own.
            if l.baseline < *lowest + 1e-6
                && let Some(k) = baselines.iter().rposition(|b| (b - l.baseline).abs() < 1e-6)
            {
                return k;
            }
            *lowest = lowest.max(l.baseline);
            baselines.push(l.baseline);
            baselines.len() - 1
        })
        .collect()
}

/// Move each line down by its distance in `by`, with its glyphs and their inline graphics.
pub(super) fn move_lines(out: &mut TextLayout, by: &[f64]) {
    for (l, d) in out.lines.iter_mut().zip(by) {
        l.baseline += d;
    }
    for g in &mut out.glyphs {
        let d = by.get(g.line).copied().unwrap_or(0.0);
        if d != 0.0 {
            let m = Affine::translate((0.0, d));
            g.outline.apply_affine(m);
            g.xf = m * g.xf;
            g.origin.y += d;
        }
    }
    // Inline art moves with its glyph's line.
    for i in &mut out.inlines {
        let d = out.glyphs.get(i.glyph).and_then(|g| by.get(g.line)).copied().unwrap_or(0.0);
        if d != 0.0 {
            let m = Affine::translate((0.0, d));
            i.xf = m * i.xf;
            i.bounds = m.transform_rect_bbox(i.bounds);
        }
    }
}

/// Are all cells upright boxes without text wrap, whose lines are as wide at every height?
fn plain(regions: &[Region]) -> bool {
    regions.iter().all(|r| (r.rect || r.polys.is_empty()) && r.wraps.is_empty())
}

/// Flow the text again in the cells `regions` as they are now. When they hold less of it than the
/// layout there is, that one stays. Whether there is a new one.
fn flow_again(cx: &mut Ctx<'_>, paras: &[Range<usize>], t: &TextObject, regions: &[Region]) -> bool {
    let laid_out = |out: &TextLayout| out.lines.last().map_or(0, |l| l.end);
    let before = laid_out(&cx.out);
    let prev = (
        std::mem::take(&mut cx.out.glyphs),
        std::mem::take(&mut cx.out.lines),
        std::mem::take(&mut cx.out.inlines),
        std::mem::take(&mut cx.out.markers),
        std::mem::take(&mut cx.out.repeat_marks),
        std::mem::replace(&mut cx.out.overflow, false),
    );
    flow(cx, paras, t, Some(regions));
    let holds = laid_out(&cx.out) >= before;
    if !holds {
        (cx.out.glyphs, cx.out.lines, cx.out.inlines, cx.out.markers, cx.out.repeat_marks, cx.out.overflow) = prev;
    }
    holds
}

/// Move the lines of cells that are aligned other than to the top by what
/// [`lines_lower`](super::LayoutOptions::lines_lower) says. Center and Bottom move all lines of a cell
/// by the first line's share. Justify moves the first and the last line each by its own share, and the
/// lines between them by their part of both, and keeps the lines at least their leading apart. A cell
/// holds the lines that fit where they are aligned, so the last one can pass its bottom by as much as
/// it goes lower.
///
/// In cells whose lines are not as wide at every height, the text flows again with its lines there. It
/// stays where it is aligned when it doesn't fit.
pub(super) fn lower_lines(cx: &mut Ctx<'_>, paras: &[Range<usize>], t: &TextObject, regions: &mut [Region]) {
    let (first, last) = cx.opts.lines_lower;
    if (first, last) == (0.0, 0.0) {
        return;
    }
    let min = cx.opts.first_baseline_min.max(0.0);
    let justify = cx.opts.vertical_align == VerticalAlign::Justify;
    let steps = if justify { baseline_steps(&cx.out, regions.len()) } else { vec![] };
    let step = |line: usize| steps.get(line).copied().unwrap_or(0);
    // How far each cell's first and last lines go, and how many baselines the last is below the first:
    // 0 when all lines go as far.
    let mut ends: Vec<Option<(f64, f64, usize)>> = vec![None; regions.len()];
    for (i, l) in cx.out.lines.iter().enumerate() {
        let Some(cell) = ends.get_mut(l.region) else { continue };
        let (_, _, count) = cell.get_or_insert_with(|| {
            let by = first * l.ascent;
            // A justified first line hangs from the top.
            let top = if justify { lowered(l.first_baseline, by, min) - l.first_baseline } else { by };
            (top, last * l.ascent, 0)
        });
        *count = step(i).max(*count);
    }
    for (r, cell) in regions.iter().zip(&mut ends) {
        if let Some((top, bottom, count)) = cell
            && *count > 0
        {
            // `gap` is what the alignment added to the leading.
            *bottom = bottom.max(*top - r.gap * *count as f64);
        }
    }
    if !plain(regions) {
        for (r, ends) in regions.iter_mut().zip(ends) {
            let Some((top, bottom, count)) = ends else { continue };
            r.shift += top;
            // The cell's bottom goes with its last line, so the cell has room for as many lines.
            if count > 0 {
                r.gap += (bottom - top) / count as f64;
                r.cell.y1 += bottom;
            } else {
                r.cell.y1 += top;
            }
        }
        flow_again(cx, paras, t, regions);
        return;
    }
    let by: Vec<f64> = cx
        .out
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| match ends.get(l.region).copied().flatten() {
            Some((top, bottom, count)) if count > 0 => top + (bottom - top) * step(i) as f64 / count as f64,
            Some((top, ..)) => top,
            None => 0.0,
        })
        .collect();
    move_lines(&mut cx.out, &by);
}

/// Area Type Options "Align" other than Top: move each cell's lines down. Rectangular cells
/// without text wrap shift their lines (centre: half the space left below the last line;
/// bottom: all of it; justify: the first line stays, each further line gets an equal share of it).
/// Other frames give lines different widths at different heights, so the text flows again with
/// each cell's lines started lower (or spaced wider) until it settles, at most eight passes; a
/// pass that would push text out of the frame is undone and retried with half the step.
pub(super) fn align_vertically(cx: &mut Ctx<'_>, paras: &[Range<usize>], t: &TextObject, regions: &mut [Region]) {
    let (align, measure) = (cx.opts.vertical_align, cx.opts.first_baseline_measure);
    if plain(regions) {
        let space = cell_space(&cx.out, regions, measure);
        let steps = if align == VerticalAlign::Justify { baseline_steps(&cx.out, regions.len()) } else { vec![] };
        let offs: Vec<f64> = cx
            .out
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let Some(Some((_, below, n))) = space.get(l.region).copied() else { return 0.0 };
                match align {
                    VerticalAlign::Top => 0.0,
                    VerticalAlign::Center => below * 0.5,
                    VerticalAlign::Bottom => below,
                    VerticalAlign::Justify if n > 1 => below * steps.get(i).copied().unwrap_or(0) as f64 / (n - 1) as f64,
                    VerticalAlign::Justify => 0.0,
                }
            })
            .collect();
        move_lines(&mut cx.out, &offs);
        // What justified lines are farther apart than their leading, for `lower_lines`.
        for (r, space) in regions.iter_mut().zip(space) {
            if let Some((_, below, n)) = space
                && n > 1
                && align == VerticalAlign::Justify
            {
                r.gap = below / (n - 1) as f64;
            }
        }
        return;
    }
    let restore = |regions: &mut [Region], saved: Vec<(f64, f64)>| {
        for (r, place) in regions.iter_mut().zip(saved) {
            (r.shift, r.gap) = place;
        }
    };
    // How much of the measured space a pass takes up: halved after a pass that lost text.
    let mut step = 1.0;
    for _ in 0..8 {
        let space = cell_space(&cx.out, regions, measure);
        let mut moved = false;
        let saved: Vec<(f64, f64)> = regions.iter().map(|r| (r.shift, r.gap)).collect();
        for (r, s) in regions.iter_mut().zip(&space) {
            let Some((above, below, n)) = *s else { continue };
            let (shift, gap) = match align {
                VerticalAlign::Top => (r.shift, r.gap),
                VerticalAlign::Center => (r.shift + (below - above) * 0.5 * step, r.gap),
                VerticalAlign::Bottom => (r.shift + below * step, r.gap),
                VerticalAlign::Justify if n > 1 => (r.shift, r.gap + below * step / (n - 1) as f64),
                VerticalAlign::Justify => (r.shift, r.gap),
            };
            let (shift, gap) = (shift.clamp(0.0, r.cell.height().max(0.0)), gap.clamp(0.0, r.cell.height().max(0.0)));
            if (shift - r.shift).abs() > 0.25 || (gap - r.gap).abs() > 0.01 {
                moved = true;
            }
            r.shift = shift;
            r.gap = gap;
        }
        if !moved {
            // The cells stay as the text was laid out in them.
            restore(regions, saved);
            return;
        }
        if !flow_again(cx, paras, t, regions) {
            // Text no longer fits (lines got narrower, or flow around a wrap object): undo the
            // pass and try a smaller step.
            restore(regions, saved);
            step *= 0.5;
            if step < 0.1 {
                return;
            }
        }
    }
}

#[cfg(test)]
#[test]
fn japanese_letters_for_the_latin_space_are_kana_kanji_and_marks_not_hangul_or_punctuation() {
    for c in ['あ', 'カ', '漢', '々', '〆', '〇', 'Ａ'] {
        assert!(is_japanese_letter(c), "{c}");
    }
    // Hangul in every form: syllables, compatibility jamo (ㄱ ㅏ), half-width jamo (ﾡ).
    for c in ['한', 'ㄱ', 'ㅏ', '\u{FFA1}', '。', '「', '・', '、', 'a'] {
        assert!(!is_japanese_letter(c), "{c}");
    }
}
