//! The text of the shapes of a locked canvas (`lc:lockedCanvas`, ECMA-376 Part 1 §20.3.2.1). A shape
//! there holds its text as DrawingML (`a:txSp`, `a:txBody`, §21.1.2), not as the WordprocessingML of
//! the other text boxes.
//!
//! - Each `a:p` is a paragraph, `a:br` starts a new one as `w:br` does, and a field (`a:fld`) is the
//!   text it holds.
//! - Character formatting (`a:rPr`): the size, in hundredths of a point, bold, italic, underline
//!   (every style but `none`), strikethrough, caps, raised and lowered text (`baseline`) as
//!   superscript and subscript, the Latin font, of the theme too, and a color given as `a:srgbClr`,
//!   without the changes to it. Other fills give the default color.
//! - Paragraph formatting (`a:pPr`): alignment, margins, the first line's indent, direction, and the
//!   space before and after that is given in points: a percentage gives none. The margin and the indent
//!   on the left are those at the paragraph's start, as in WordprocessingML.
//! - A paragraph takes what it doesn't say from its level of the shape's list styles (`a:lstStyle`),
//!   and so do its runs. As [MS-OI29500] §2.1 says on §21.1.2.2.2 and §21.1.2.3.8, `a:defPPr` and the
//!   `a:defRPr` of an `a:pPr` are not used. A size that nothing gives is 18 pt ([MS-OE376] §2.1, on
//!   Part 4 §5.1.5.3.9). The styles of the document and the shape's style are not read for this text:
//!   a font or a color that nothing gives is that of new type.
//! - Line spacing and bullets are not read. A paragraph with a bullet doesn't hang its first line, which
//!   has nothing to put there.
//! - A table (`a:tbl`, §21.1.3.13) has the rows and tabs of one of WordprocessingML: each row is a
//!   paragraph, whose cells (`a:tc`) are separated by tabs, and which has the paragraph formatting of its
//!   last cell with a paragraph. Of the cells merged into one, only the first has text, which is that of
//!   the merged cell: [MS-OI29500] §2.1 says on §21.1.3.13 and §21.1.3.16 which these are. A cell that
//!   continues one to its left (`hMerge`) is no cell, and one that continues one above it (`vMerge`) is a
//!   blank cell without a paragraph. The rows and tabs are then those of a WordprocessingML table with
//!   `w:gridSpan` and blank `w:vMerge` cells. The text that a `w:vMerge` cell does have is placed, unlike
//!   that of a `vMerge` cell here. A bullet's paragraph has no margin and no indent at its start in a
//!   table, where they would be those of the row. The table's style, fills and borders are not read.
//!
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.textshape>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.runproperties>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.paragraphproperties>
//! - <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/18292376-7677-4792-8422-8024b97ec52f>
//! - <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/a58bef0c-c9b5-42ca-9bb3-ebd6657a1a94>
//! - <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oe376/4823e093-d57b-4b05-91a6-4858174d8b64>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.tablecell>
//! - <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/87e635df-37bf-42ef-87b6-fdd8abac88e1>
//! - <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/f9366bfc-1f6c-4e97-a2f5-40f83aebb61c>

use super::pictures::{emu, get, has_fill, number, percentage};
use super::{Align, Chars, El, Kashida, Para, ParaProps, Reader, RunProps, Script, hex};

/// The size of text that names none, in half points.
const DEFAULT_SIZE: f64 = 36.0;

/// A level of the list styles of a shape (`a:lvl1pPr` to `a:lvl9pPr`).
#[derive(Clone, Copy, Default)]
struct Level {
    para: ParaProps,
    run: RunProps,
    bullet: Option<bool>,
}

/// Does the text `body` (`a:txBody`) of a shape have more than blank paragraphs?
pub(super) fn has_text(body: &El) -> bool {
    let runs = body.elements().filter(|n| n.name == "a:p").flat_map(El::elements).filter(|n| matches!(n.name.as_str(), "a:r" | "a:fld"));
    runs.flat_map(El::elements).any(|n| n.name == "a:t" && !n.text().trim().is_empty())
}

/// Does the table `table` (`a:tbl`) have a cell with more than blank paragraphs?
pub(super) fn table_has_text(table: &El) -> bool {
    table_rows(table).into_iter().flatten().flatten().any(has_text)
}

/// The rows of the table `table` (`a:tbl`) that have cells, each cell as its text (`a:txBody`). None: the
/// cell is blank, or its text is that of the cell above it that it is merged into.
fn table_rows(table: &El) -> Vec<Vec<Option<&El>>> {
    let mut rows = vec![];
    for row in table.elements().filter(|n| n.name == "a:tr") {
        let mut cells = vec![];
        for cell in row.elements().filter(|n| n.name == "a:tc") {
            let merged = |name: &str| is_on(cell, name) == Some(true);
            // The first cell has none to its left, nor the first row one above it, to be merged into.
            if !cells.is_empty() && merged("hMerge") {
                continue;
            }
            let covered = !rows.is_empty() && merged("vMerge");
            cells.push(get(cell, "a:txBody").filter(|_| !covered));
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    rows
}

/// The formatting of text that nothing formats.
fn unformatted() -> Chars {
    Chars { half_points: Some(DEFAULT_SIZE), ..Chars::default() }
}

impl Reader<'_> {
    /// Reads the text of the table `table` (`a:tbl`).
    pub(super) fn shape_table(&mut self, table: &El) {
        self.rows(table_rows(table), |r, body| {
            if let Some(body) = body {
                r.shape_text(body);
            }
            // A cell without a paragraph takes the formatting of the one before it in its row.
            r.pending = r.pending.or(r.cell_end).or_else(|| Some((Para::default(), unformatted())));
        });
    }

    /// Reads the paragraphs of the text `body` (`a:txBody`) of a shape.
    pub(super) fn shape_text(&mut self, body: &El) {
        // Read once, however many paragraphs the shape has.
        let levels = get(body, "a:lstStyle").map(|n| self.list_styles(n)).unwrap_or_default();
        for p in body.elements().filter(|n| n.name == "a:p") {
            if self.full {
                return;
            }
            self.shape_paragraph(p, &levels);
        }
    }

    /// The nine levels of the list styles `n` (`a:lstStyle`).
    fn list_styles(&mut self, n: &El) -> [Option<Level>; 9] {
        let mut levels = [None; 9];
        for c in n.elements() {
            let number = c.name.strip_prefix("a:lvl").and_then(|name| name.strip_suffix("pPr")).and_then(|n| n.parse::<usize>().ok());
            let level = number.and_then(|n| levels.get_mut(n.checked_sub(1)?));
            if let Some(level) = level.filter(|level| level.is_none()) {
                let run = get(c, "a:defRPr").map(|n| self.shape_run_props(n)).unwrap_or_default();
                *level = Some(Level { para: shape_para_props(c), run, bullet: bullet(c) });
            }
        }
        levels
    }

    /// A paragraph (`a:p`).
    fn shape_paragraph(&mut self, p: &El, levels: &[Option<Level>; 9]) {
        self.flush();
        let ppr = get(p, "a:pPr");
        // A paragraph that names no level is at the first one.
        let level = ppr.and_then(|n| n.attr("lvl")).and_then(|v| v.trim().parse().ok()).unwrap_or(0_usize);
        let level = levels.get(level).copied().flatten().unwrap_or_default();
        let (mut para, mut base) = (Para::default(), unformatted());
        para.apply(&level.para);
        base.apply(&level.run, false);
        if let Some(n) = ppr {
            para.apply(&shape_para_props(n));
        }
        if ppr.and_then(bullet).or(level.bullet) == Some(true) {
            // A table row has one paragraph for all its cells, which no cell's bullet indents.
            (para.start, para.first) = if self.tables > 0 { (0.0, 0.0) } else { (para.start, para.first.max(0.0)) };
        }
        let mark = self.shape_chars(get(p, "a:endParaRPr"), base);
        // A shape's paragraph is in none of the document's lists.
        (self.numbered, self.marked) = (None, false);
        (self.para, self.base, self.mark) = (para, base, mark);
        for c in p.elements() {
            match c.name.as_str() {
                "a:r" | "a:fld" => {
                    let chars = self.shape_chars(get(c, "a:rPr"), base);
                    for t in c.elements().filter(|n| n.name == "a:t") {
                        // A line end in the XML is a space: only `a:br` breaks the line.
                        for ch in t.text().chars() {
                            self.put(if matches!(ch, '\n' | '\r') { ' ' } else { ch }, chars);
                        }
                    }
                }
                "a:br" => {
                    let chars = self.shape_chars(get(c, "a:rPr"), base);
                    self.line_break(chars);
                }
                _ => {}
            }
        }
        // A line break at the paragraph's end is written before the paragraph ends.
        self.flush();
        self.pending = Some((self.para, mark));
    }

    /// The formatting `base` with the run properties `rpr` over it.
    fn shape_chars(&mut self, rpr: Option<&El>, base: Chars) -> Chars {
        let mut chars = base;
        if let Some(n) = rpr {
            let props = self.shape_run_props(n);
            chars.apply(&props, false);
        }
        chars
    }

    /// The run properties of an `a:rPr`, `a:defRPr` or `a:endParaRPr` element.
    fn shape_run_props(&mut self, n: &El) -> RunProps {
        let caps = n.attr("cap");
        let strike = n.attr("strike");
        let font = get(n, "a:latin").and_then(|f| f.attr("typeface")).and_then(|name| match name.trim() {
            "+mj-lt" => self.theme[0].clone(),
            "+mn-lt" => self.theme[1].clone(),
            // The theme's fonts for other scripts.
            name if name.starts_with('+') => None,
            name => Some(super::font_name(name)),
        });
        let rgb = || get(n, "a:solidFill").and_then(|f| get(f, "a:srgbClr")).and_then(|c| c.attr("val")).and_then(hex);
        RunProps {
            font: font.and_then(|name| self.font_number(name)),
            half_points: number(n, "sz").filter(|v| *v > 0.0).map(|v| v / 50.0),
            bold: is_on(n, "b"),
            italic: is_on(n, "i"),
            caps: caps.map(|v| v == "all"),
            small_caps: caps.map(|v| v == "small"),
            strike: strike.map(|v| v == "sngStrike"),
            dstrike: strike.map(|v| v == "dblStrike"),
            underline: n.attr("u").map(|v| v != "none"),
            script: n.attr("baseline").and_then(percentage).map(|v| match v {
                v if v > 0.0 => Script::Super,
                v if v < 0.0 => Script::Sub,
                _ => Script::Normal,
            }),
            // A fill that isn't read still replaces the color of the level.
            color: has_fill(n).then(rgb),
            ..RunProps::default()
        }
    }
}

/// The paragraph properties of an `a:pPr` element or of a level of the list styles.
fn shape_para_props(n: &El) -> ParaProps {
    // Twentieths of a point.
    let length = |name: &str| emu(n, name).map(|v| v * 20.0);
    // A space that isn't read still replaces that of the level.
    let space = |name: &str| get(n, name).map(|s| get(s, "a:spcPts").and_then(|s| number(s, "val")).map_or(0.0, |v| v / 5.0));
    ParaProps {
        align: match n.attr("algn") {
            Some("l") => Some(Align::Left),
            Some("ctr") => Some(Align::Center),
            Some("r") => Some(Align::Right),
            Some("just") => Some(Align::Both(Kashida::None)),
            Some("justLow") => Some(Align::Both(Kashida::Short)),
            Some("dist" | "thaiDist") => Some(Align::Distribute),
            _ => None,
        },
        start: length("marL"),
        end: length("marR"),
        first: length("indent"),
        before: space("a:spcBef"),
        after: space("a:spcAft"),
        bidi: is_on(n, "rtl"),
        ..ParaProps::default()
    }
}

/// Whether paragraphs with the properties `n` have a bullet or a number. None: `n` doesn't say.
fn bullet(n: &El) -> Option<bool> {
    n.elements().find_map(|c| match c.name.as_str() {
        "a:buNone" => Some(false),
        "a:buChar" | "a:buAutoNum" | "a:buBlip" => Some(true),
        _ => None,
    })
}

/// Whether `n`'s attribute `name` is on. None: `n` doesn't say.
fn is_on(n: &El, name: &str) -> Option<bool> {
    n.attr(name).map(|v| matches!(v.trim(), "1" | "true" | "on"))
}
