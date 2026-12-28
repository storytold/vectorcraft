//! The swatches of the editing data: the section between `%AI5_BeginPalette` and
//! `%AI5_EndPalette`, as written in files users sent.
//!
//! - `0 0 Pb` starts the swatches and `PB` ends them.
//! - Each swatch is its paint, then an optional `(name)`, then `Pc`. The paint is a colour operator
//!   (`g`, `k`, `Xa`: a process colour; `x`, `Xx`: a spot colour; `Xk`: a global process colour), a
//!   gradient (`Bb` … `flag (gradient) … Bg` … `BB`) or a pattern (`(pattern) … p`). `Xs` and `Xz`
//!   paint with Registration, which every document has.
//! - In data VectorCraft wrote, a pattern's matrix is where the swatch places the pattern: it moves,
//!   turns and scales the tile, in the pattern's space (y up, the tile's lower left corner its
//!   origin). In other data a pattern swatch is unplaced, whatever its matrix.
//! - A swatch without a name (version 7 files write none) is named by its spot colour, gradient or
//!   pattern, or by its values as [`color_name`] gives them. `Pn` (the None swatch) and a `Pc` with
//!   no paint before it add nothing: the document has `[None]` already.
//! - `flag (name) count Pg` starts a colour group: the swatches up to the next `Pg` or `PB` are
//!   its own.
//! - Newer files write the swatches between `%AI17_Begin_Content_if_version_gt` and
//!   `%AI17_Alternate_Content`, then again for older versions up to `%AI17_End_Versioned_Content`:
//!   the first are read, the others skipped.
//!
//! Anything else in the section (an operator it doesn't know) is left alone: the swatches around
//! it still come in, and a paint before it makes no swatch.
//!
//! "AI7 spec": Adobe Illustrator File Format Specification, version 7.0 (1998), listed by PRONOM at
//! https://www.nationalarchives.gov.uk/PRONOM/fmt/423; §11 documents the palette operators, and its
//! example writes the swatches without names.

use craft_geom::Affine;
use vectorcraft_color::Color;
use vectorcraft_doc::swatches::color_name;

use super::lex::{Lexer, Tok};
use super::obj::{Names, ReadAs, V, paint_text};
use super::paint::{self, Named};

/// Largest number of swatches read from one palette.
const MAX_SWATCHES: usize = 20_000;
/// Largest number of values kept between two operators.
const MAX_VALUES: usize = 64;

/// A swatch's paint, as the palette gives it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cell {
    /// A colour: its full colour, whether it's global and whether it's an ink of its own.
    Color { color: Color, global: bool, spot: bool },
    /// The gradient defined under this name (`%AI5_BeginGradient`).
    Gradient(String),
    /// The pattern defined under this name (`%AI3_BeginPattern`), and the matrix of its `p`
    /// ([`pattern_matrix`]).
    Pattern(String, Affine),
}

/// A swatch of the palette: its name and paint.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub name: String,
    /// The swatch inherits the display name of its gradient or pattern.
    pub from_paint: bool,
    /// The internal key of an explicit label that is shortened or is the name of the swatch's gradient or
    /// pattern, used to keep its name notes.
    pub read_as: Option<String>,
    pub cell: Cell,
}

impl Entry {
    /// A color swatch.
    fn color(name: String, color: Color, global: bool, spot: bool) -> Self {
        Self { name, from_paint: false, read_as: None, cell: Cell::Color { color, global, spot } }
    }

    /// A swatch that `cell` makes of the gradient or pattern the file names `name` ([`Names::paint`]),
    /// named by it.
    fn of_paint(cell: impl FnOnce(String) -> Cell, name: String) -> Self {
        Self { name: paint_text(&name), from_paint: true, read_as: None, cell: cell(name) }
    }

    /// Apply the explicit label, if any, and report whether the resulting name was shortened.
    fn label(&mut self, label: Option<String>, shortened: bool) -> bool {
        match (label, &self.cell) {
            (Some(label), Cell::Color { .. }) => {
                self.name = label;
                shortened
            }
            (Some(label), Cell::Gradient(paint) | Cell::Pattern(paint, _)) if label != *paint => {
                (self.name, self.from_paint) = (paint_text(&label), false);
                self.read_as = (self.name != label).then_some(label);
                self.read_as.is_some()
            }
            (None, Cell::Color { .. }) => shortened,
            // Shortening the paint's own name is tracked at its definition or page fallback.
            (label, _) => {
                self.read_as = label;
                false
            }
        }
    }
}

/// The palette: the swatches outside any group, then each colour group's, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Palette {
    pub swatches: Vec<Entry>,
    pub groups: Vec<(String, Vec<Entry>)>,
    /// The spot swatches that have an RGB color beside their CMYK one ([`Named::rgb`]): each one's name,
    /// CMYK color and RGB color.
    pub sources: Vec<(String, Color, Color)>,
}

impl Palette {
    pub fn is_empty(&self) -> bool {
        self.swatches.is_empty() && self.groups.iter().all(|(_, s)| s.is_empty())
    }

    /// The names and colors of the global colors among the swatches, in order.
    pub fn colors(&self) -> impl Iterator<Item = (String, Color)> {
        self.swatches.iter().chain(self.groups.iter().flat_map(|(_, s)| s)).filter_map(|e| match &e.cell {
            Cell::Color { color, global: true, .. } => Some((e.name.clone(), *color)),
            _ => None,
        })
    }

    /// The names of the global process colors among the swatches.
    pub fn process_names(&self) -> impl Iterator<Item = String> {
        self.swatches.iter().chain(self.groups.iter().flat_map(|(_, s)| s)).filter_map(|e| match &e.cell {
            Cell::Color { global: true, spot: false, .. } => Some(e.name.clone()),
            _ => None,
        })
    }

    /// The names the palette gives its color groups and swatches, except the name a swatch takes
    /// from its gradient or pattern.
    pub fn own_names(&self) -> impl Iterator<Item = &str> {
        let swatches = self.swatches.iter().chain(self.groups.iter().flat_map(|(_, s)| s)).filter(|e| !e.from_paint);
        self.groups.iter().map(|(name, _)| name.as_str()).chain(swatches.map(|e| e.name.as_str()))
    }
}

/// The palette of `data`: what follows `%AI5_BeginPalette`, up to its end, its names read by
/// `names`.
pub(super) fn palette(data: &[u8], names: &mut Names) -> Palette {
    let mut lex = Lexer::new(data);
    // Only the names of the swatches kept count as shortened.
    let shortened = names.take_shortened();
    let mut kept_short = Vec::new();
    let mut out = Palette::default();
    let mut vals: Vec<V> = Vec::new();
    // The array brackets among them.
    let mut marks: Vec<Mark> = Vec::new();
    // The paint of the swatch being read, with the name it gets when `Pc` gives none, and whether that
    // is a color's name that was shortened.
    let (mut cell, mut cell_short) = (None::<Entry>, false);
    // The CMYK and RGB colors of the last color, if it is a spot ink with both.
    let mut cell_source = None;
    // How many swatches have been read.
    let mut count = 0usize;
    // Inside a gradient's `Bb` … `BB`.
    let mut in_gradient = false;
    // How deep in versioned content, and the depth of the block whose later alternatives (which
    // repeat its first) are being skipped, nested blocks in them included.
    let (mut depth, mut skipping) = (0usize, None::<usize>);
    while let Some(t) = lex.next_token() {
        if let Tok::Comment(c) = t.tok {
            let line = String::from_utf8_lossy(c);
            if line.contains("_Begin_Content_if_version") {
                depth = depth.saturating_add(1);
            } else if line.contains("_Alternate_Content") {
                skipping = skipping.or(Some(depth));
            } else if line.contains("_End_Versioned_Content") {
                if skipping == Some(depth) {
                    skipping = None;
                }
                depth = depth.saturating_sub(1);
            }
            continue;
        }
        if skipping.is_some() {
            continue;
        }
        let w = match t.tok {
            Tok::Num(v) => {
                push(&mut vals, V::Num(v));
                continue;
            }
            Tok::Str(s) | Tok::Hex(s) => {
                push(&mut vals, V::Str(s));
                continue;
            }
            Tok::Word(w) => std::str::from_utf8(w).unwrap_or("?"),
            // A name or image data, which no paint has.
            _ => {
                mark(&mut marks, "", &vals);
                continue;
            }
        };
        match w {
            // Array brackets: a pattern's matrix is between them.
            "[" => {
                mark(&mut marks, "[", &vals);
                continue;
            }
            "]" => {
                mark(&mut marks, "]", &vals);
                continue;
            }
            "Bb" => {
                in_gradient = true;
                cell = None;
            }
            "Bg" if in_gradient => {
                if let Some(name) = last_string(&vals).and_then(|v| names.paint(v, ReadAs::GRADIENT)) {
                    cell = Some(Entry::of_paint(Cell::Gradient, name));
                }
            }
            "BB" => in_gradient = false,
            "p" => {
                let matrix = pattern_matrix(&vals, &marks);
                let pattern = |name: String| Cell::Pattern(name, matrix);
                cell = first_string(&vals).and_then(|v| names.paint(v, ReadAs::PATTERN)).map(|name| Entry::of_paint(pattern, name));
            }
            "Xs" | "Xz" | "XS" | "XZ" => cell = None,
            "g" | "k" | "x" | "Xa" | "Xx" | "Xk" => {
                names.take_shortened();
                cell_source = None;
                cell = paint::color_op_in(w, &vals, names).and_then(|(p, named)| match named {
                    Some(Named { name, color, rgb, spot, .. }) => {
                        cell_source = rgb.filter(|_| spot).map(|ink| (color, ink));
                        Some(Entry::color(name, color, true, spot))
                    }
                    None => p.color().map(|color| Entry::color(color_name(color), color, false, false)),
                });
                cell_short = !names.take_shortened().is_empty();
            }
            "Pg" => {
                cell = None;
                // Capped as swatches are: a file of many `Pg` would make as many empty groups.
                if let Some(name) = first_string(&vals).and_then(|v| names.text(v))
                    && out.groups.len() < MAX_SWATCHES
                {
                    out.groups.push((name, Vec::new()));
                }
            }
            "Pc" => {
                // The name before `Pc`, or the one the paint gives; `[Registration]` and the other
                // built-in swatches every document has are left out. The name is shortened as the
                // paints linked to it have it. A swatch is named by its gradient or pattern when the
                // file gives both the same name, not when they are the same once shortened.
                names.take_shortened();
                let color = matches!(&cell, Some(Entry { cell: Cell::Color { .. }, .. }));
                let name = last_string(&vals).and_then(|v| if color { names.swatch(v) } else { names.paint(v, ReadAs::LABEL) });
                if let Some(mut e) = cell.take()
                    && !name.as_ref().is_some_and(|n| n.starts_with('['))
                    && count < MAX_SWATCHES
                {
                    let shortened = if name.is_some() { !names.take_shortened().is_empty() } else { cell_short };
                    if e.label(name, shortened) {
                        kept_short.push(e.read_as.as_ref().unwrap_or(&e.name).clone());
                    }
                    count += 1;
                    if let Some((shown, ink)) = cell_source.filter(|_| color) {
                        out.sources.push((e.name.clone(), shown, ink));
                    }
                    match out.groups.last_mut() {
                        Some((_, g)) => g.push(e),
                        None => out.swatches.push(e),
                    }
                }
            }
            // A gradient's other operators (its focal point, its matrices) are part of its paint.
            _ if in_gradient => {}
            // Anything else ends the paint before it, which no `Pc` then makes a swatch of.
            _ => cell = None,
        }
        vals.clear();
        marks.clear();
    }
    names.keep_shortened(shortened, kept_short.iter().map(String::as_str));
    out
}

fn push(vals: &mut Vec<V>, v: V) {
    if vals.len() < MAX_VALUES {
        vals.push(v);
    }
}

/// A bracket among the values between two operators (`[`, `]`, or `""` for something that is neither a
/// bracket nor a value), and how many values are before it.
type Mark = (&'static str, usize);

/// Note bracket `what` after `vals`. A pattern's matrix has two, so those after the third are not
/// kept.
fn mark(marks: &mut Vec<Mark>, what: &'static str, vals: &[V]) {
    if marks.len() < 3 {
        marks.push((what, vals.len()));
    }
}

/// The matrix of `(name) px py sx sy angle rf r k ka [a b c d tx ty] p` (AI7 spec, §5.4.1), whose
/// brackets are `marks`: the six numbers between them. The identity when the operands are any others,
/// or a number isn't finite.
fn pattern_matrix(vals: &[V], marks: &[Mark]) -> Affine {
    let [V::Str(_), numbers @ ..] = vals else { return Affine::IDENTITY };
    if marks != [("[", 10), ("]", 16)] || vals.len() != 16 {
        return Affine::IDENTITY;
    }
    let n: Option<Vec<f64>> = numbers.iter().map(V::num).collect();
    n.as_deref().and_then(|n| n.get(9..)).and_then(paint::affine).unwrap_or(Affine::IDENTITY)
}

fn first_string(vals: &[V]) -> Option<&V> {
    vals.iter().find(|v| matches!(v, V::Str(_)))
}

fn last_string(vals: &[V]) -> Option<&V> {
    vals.iter().rev().find(|v| matches!(v, V::Str(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(name: &str, color: Color, global: bool, spot: bool) -> Entry {
        Entry::color(name.into(), color, global, spot)
    }

    fn palette(data: &[u8]) -> Palette {
        super::palette(data, &mut Names::default())
    }

    /// A color swatch's long name is shortened as the spot color's own is, so that the two match.
    #[test]
    fn a_long_swatch_name_matches_its_color() {
        use super::super::obj::{MAX_SWATCH_NAME, SWATCH_NAMES_SHORTENED, short_swatch_name};
        let long = "x".repeat(MAX_SWATCH_NAME + 1);
        let short = short_swatch_name(&long).unwrap();
        let mut names = Names::default();
        let p = super::palette(format!("0 0 Pb\n0 1 1 0 ({long}) 0 x\n({long})\nPc\n0 1 1 0 ({long}) 0 x\nPc\nPB\n").as_bytes(), &mut names);
        let swatch = color(&short, Color::cmyk(0.0, 1.0, 1.0, 0.0), true, true);
        assert_eq!(p.swatches, [swatch.clone(), swatch]);
        assert_eq!(names.notes(), [SWATCH_NAMES_SHORTENED]);
    }

    /// A gradient's or pattern's long name is shortened in its paint and before `Pc` alike, so the
    /// swatch is still named by its paint; a swatch's own long name leaves the note.
    #[test]
    fn a_long_gradient_or_pattern_name_matches_its_swatch() {
        use super::super::obj::{MAX_SWATCH_NAME, SWATCH_NAMES_SHORTENED, short_swatch_name};
        let long = "x".repeat(MAX_SWATCH_NAME + 1);
        let short = short_swatch_name(&long).unwrap();
        let (shade, dots) = (
            format!("Bb\n2 ({long}) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n({long})\nPc\n"),
            format!("({long}) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n({long})\nPc\n"),
        );
        let mut names = Names::default();
        let p = super::palette(format!("0 0 Pb\n{shade}{dots}PB\n").as_bytes(), &mut names);
        let paint = Names::default().paint_bytes(long.as_bytes(), ReadAs::GRADIENT);
        let entry = |cell: Cell| Entry { name: short.clone(), from_paint: true, read_as: Some(paint.clone()), cell };
        assert_eq!(p.swatches, [entry(Cell::Gradient(paint.clone())), entry(Cell::Pattern(paint.clone(), Affine::IDENTITY))]);
        assert_eq!(p.own_names().count(), 0);
        assert!(names.notes().is_empty());
        let own = format!("0 0 Pb\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n({long})\nPc\nPB\n");
        let p = super::palette(own.as_bytes(), &mut names);
        let read_as = Some(Names::default().paint_bytes(long.as_bytes(), ReadAs::LABEL));
        let cell = Cell::Pattern("Dots".into(), Affine::IDENTITY);
        assert_eq!(p.swatches, [Entry { name: short.clone(), from_paint: false, read_as, cell }]);
        assert_eq!(names.notes(), [SWATCH_NAMES_SHORTENED]);
    }

    /// A swatch whose name in the file is the text its gradient's or pattern's longer name is shortened
    /// to has a name of its own, which wasn't shortened.
    #[test]
    fn a_name_like_a_shortened_one_is_the_swatchs_own() {
        use super::super::obj::{MAX_SWATCH_NAME, SWATCH_NAMES_SHORTENED, short_swatch_name};
        let long = "x".repeat(MAX_SWATCH_NAME + 1);
        let short = short_swatch_name(&long).unwrap();
        for (paint, own) in [(long.clone(), short.clone()), (format!("{long}\n1"), format!("{short}\n1"))] {
            let body = format!(
                "0 0 Pb\nBb\n2 ({paint}) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n({own})\nPc\n({paint}) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n({own})\nPc\nPB\n",
                paint = paint.replace('\n', "\\n"),
                own = own.replace('\n', "\\n")
            );
            let mut names = Names::default();
            let p = super::palette(body.as_bytes(), &mut names);
            assert!(p.swatches.iter().all(|e| !e.from_paint));
            assert_eq!(p.own_names().collect::<Vec<_>>(), [own.as_str(); 2]);
            assert!(names.notes().is_empty(), "{:?}", names.notes());
        }
        // The names of colors too: only one the palette shortened leaves the note, not one that is the
        // text the color's own name is shortened to.
        for (name, notes) in [(&short, &[][..]), (&long, &[SWATCH_NAMES_SHORTENED][..])] {
            let mut names = Names::default();
            let p = super::palette(format!("0 0 Pb\n0 1 1 0 ({long}) 0 x\n({name})\nPc\nPB\n").as_bytes(), &mut names);
            assert_eq!(p.own_names().collect::<Vec<_>>(), [short.as_str()]);
            assert_eq!(names.notes(), notes);
        }
    }

    /// The long names of swatches the palette leaves out give no note that names were shortened: the
    /// built-in ones, those past the limit, and a paint's own when `Pc` names its swatch or none
    /// follows it. A name shortened before the palette keeps its note.
    #[test]
    fn long_names_of_swatches_left_out_leave_no_note() {
        use super::super::obj::{MAX_SWATCH_NAME, SWATCH_NAMES_SHORTENED};
        let long = "x".repeat(MAX_SWATCH_NAME + 1);
        let full = "0 0 0 1 k\nPc\n".repeat(MAX_SWATCHES);
        for (body, kept) in [
            (format!("0 0 0 1 k\n([{long})\nPc\n"), 0),
            (format!("0 1 1 0 ({long}) 0 x\n(Red)\nPc\n"), 1),
            (format!("0 1 1 0 ({long}) 0 x\n0 0 0 1 k\nPc\n"), 1),
            (format!("{full}0 0 0 1 k\n({long})\nPc\n"), MAX_SWATCHES),
        ] {
            let mut names = Names::default();
            let p = super::palette(format!("0 0 Pb\n{body}PB\n").as_bytes(), &mut names);
            assert_eq!((p.swatches.len(), names.notes()), (kept, vec![]));
            names.swatch_bytes(long.as_bytes());
            super::palette(b"0 0 Pb\n0 0 0 1 k\n(Black)\nPc\nPB\n", &mut names);
            assert_eq!(names.notes(), [SWATCH_NAMES_SHORTENED]);
        }
    }

    /// Swatch, group and spot colour names that aren't UTF-8 are read in the encoding picked.
    #[test]
    fn palette_names_read_in_the_encoding() {
        let mut names = Names::new(super::super::obj::NameEncoding::ShiftJis);
        // 赤 (red) and 色 (color) in Shift_JIS.
        let p = super::palette(b"0 0 Pb\n0 (\x90\x46) 1 Pg\n0 1 1 0 (\x90\xd4) 0 x\n(\x90\xd4)\nPc\nPB\n", &mut names);
        assert_eq!(p.groups.first().map(|(n, s)| (n.as_str(), s.len())), Some(("色", 1)));
        assert_eq!(p.groups.first().and_then(|(_, s)| s.first()), Some(&color("赤", Color::cmyk(0.0, 1.0, 1.0, 0.0), true, true)));
        assert_eq!(names.notes().len(), 2);
    }

    #[test]
    fn a_palette_gives_its_swatches_in_order() {
        let p = palette(
            b"0 0 Pb\n1 1 1 1 ([Registration]) 0 Xs\n([Registration])\nPc\n\
              0 0 0 1 k\n(Black)\nPc\n\
              0.1 0.9 0.8 0 (Ink 185) 0 x\n(Ink 185)\nPc\n\
              0 0.5 1 0 1 0.5 0 (Brand) 0 1 Xk\n(Brand)\nPc\n\
              0.5 0.5 0.5 0 50 40 -20 (Lab ink) 0 2 Xx\n(Lab ink)\nPc\n\
              Bb\n2 (Sky) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n(Sky)\nPc\n\
              (Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Dots)\nPc\nPB\n",
        );
        assert!(p.groups.is_empty());
        // A label that names the swatch's own gradient or pattern is kept for the notes on its name.
        let labeled = |e: Entry| Entry { read_as: Some(e.name.clone()), ..e };
        assert_eq!(
            p.swatches,
            vec![
                color("Black", Color::cmyk(0.0, 0.0, 0.0, 1.0), false, false),
                color("Ink 185", Color::cmyk(0.1, 0.9, 0.8, 0.0), true, true),
                color("Brand", Color::rgb(1.0, 0.5, 0.0), true, false),
                color("Lab ink", Color::lab(50.0, 40.0, -20.0), true, true),
                labeled(Entry::of_paint(Cell::Gradient, "Sky".into())),
                labeled(Entry::of_paint(|name| Cell::Pattern(name, Affine::IDENTITY), "Dots".into())),
            ]
        );
    }

    /// A pattern's matrix is the six numbers in brackets after its other nine operands; with fewer,
    /// with more or with none, it is the identity.
    #[test]
    fn a_patterns_matrix_is_read_whole_or_not_at_all() {
        let matrices: Vec<Cell> = palette(
            b"0 0 Pb\n(Dots) 0 0 1 1 0 0 0 0 0 [2 0 0 -3 4 5.5] p\n(A)\nPc\n(Dots) 0 0 1 1 0 0 0 0 0 [2 0 0 3 4] p\n(B)\nPc\n\
              (Dots) 0 0 1 1 0 0 0 0 0 [2 0 0 3 4 5 6] p\n(C)\nPc\n(Dots) 0 0 1 1 0 0 0 0 0 p\n(D)\nPc\n(Dots) p\n(E)\nPc\nPB\n",
        )
        .swatches
        .into_iter()
        .map(|e| e.cell)
        .collect();
        let read = Cell::Pattern("Dots".into(), Affine::new([2.0, 0.0, 0.0, -3.0, 4.0, 5.5]));
        let none = Cell::Pattern("Dots".into(), Affine::IDENTITY);
        assert_eq!(matrices, [read, none.clone(), none.clone(), none.clone(), none]);
    }

    /// Operands that only hold six numbers after nine once their brackets, strings and names are
    /// passed over have no matrix: it is the identity.
    #[test]
    fn a_patterns_matrix_is_read_between_its_brackets_only() {
        for operands in [
            "(Dots) 0 0 1 1 0 0 0 0 [2 0 0 3 4 5 6]",
            "(Dots) 0 0 1 1 0 0 0 0 0 2 [0 0 3 4 5]",
            "(Dots) 0 0 1 1 0 0 0 0 0 [2 0 (x) 0 3 4 5]",
            "(Dots) 0 0 1 1 (x) 0 0 0 0 0 [2 0 0 3 4 5]",
            "(Dots) 0 0 1 1 0 0 0 0 0 [2 0 /x 0 3 4 5]",
            "(Dots) 0 0 1 1 0 0 0 0 0 [2 0 0] [3 4 5]",
            "(Dots) 0 0 1 1 0 0 0 0 0 [2 0 0 3 4 5",
            "(Dots) 0 0 1 1 0 0 0 0 0 2 0 0 3 4 5",
        ] {
            let cells: Vec<Cell> = palette(format!("0 0 Pb\n{operands} p\n(A)\nPc\nPB\n").as_bytes()).swatches.into_iter().map(|e| e.cell).collect();
            assert_eq!(cells, [Cell::Pattern("Dots".into(), Affine::IDENTITY)], "{operands}");
        }
    }

    #[test]
    fn colour_groups_hold_the_swatches_after_them() {
        let p = palette(
            b"0 0 Pb\n0 0 0 0 k\n(White)\nPc\n1 (Greys) 1 Pg\n0 0 0 0.5 k\n(K50)\nPc\n0 (Inks) 1 Pg\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\nPB\n",
        );
        assert_eq!(p.swatches.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["White"]);
        let groups: Vec<(&str, Vec<&str>)> = p.groups.iter().map(|(n, s)| (n.as_str(), s.iter().map(|e| e.name.as_str()).collect())).collect();
        assert_eq!(groups, [("Greys", vec!["K50"]), ("Inks", vec!["Red ink"])]);
    }

    #[test]
    fn versioned_swatches_are_read_once() {
        let p = palette(
            b"0 0 Pb\n%AI17_Begin_Content_if_version_gt:24 15\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\n\
              %AI17_Alternate_Content\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\n%AI17_End_Versioned_Content\nPB\n",
        );
        assert_eq!(p.swatches.len(), 1);
    }

    /// Three alternatives, and versioned content nested in a later one: still one swatch.
    #[test]
    fn versioned_swatches_with_more_alternatives_are_read_once() {
        let p = palette(
            b"0 0 Pb\n%AI17_Begin_Content_if_version_gt:24 15\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\n\
              %AI17_Alternate_Content_if_version_gt:24 10\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\n\
              %AI17_Begin_Content_if_version_gt:23 1\n0 0 0 1 k\n(Black)\nPc\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n\
              0 0 1 0 k\n(Yellow)\nPc\n\
              %AI17_Alternate_Content\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\n%AI17_End_Versioned_Content\n0 0 0 1 k\n(After)\nPc\nPB\n",
        );
        assert_eq!(p.swatches.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Red ink", "After"]);
    }

    #[test]
    fn what_it_doesnt_know_leaves_the_other_swatches() {
        let p = palette(b"0 0 Pb\n1 2 3 Zz\n(Odd)\nPc\n(no paint) Pc\n0 0 0 1 k\n(Black)\nPc\nPB\n");
        assert_eq!(p.swatches.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Black"]);
    }

    /// An operator it doesn't know after a paint ends that paint: the `Pc` after it makes no swatch.
    #[test]
    fn a_paint_before_an_unknown_operator_makes_no_swatch() {
        let p = palette(b"0 0 Pb\n0 1 1 0 k\nZz\n(Odd)\nPc\n0.5 g\n1 (Group) 1 Pg\nPc\n0 0 0 1 k\n(Black)\nPc\nPB\n");
        assert_eq!(p.swatches.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), Vec::<&str>::new());
        let groups: Vec<(&str, Vec<&str>)> = p.groups.iter().map(|(n, s)| (n.as_str(), s.iter().map(|e| e.name.as_str()).collect())).collect();
        assert_eq!(groups, [("Group", vec!["Black"])]);
    }

    /// The palette of the AI7 spec's example (§11): `Pn`, then each swatch's paint and `Pc` with no
    /// name, then a last `Pc`. Each swatch is named by its spot colour or gradient, or by its values;
    /// `1 g` is white (§5.4.1).
    #[test]
    fn swatches_without_names_are_named_by_their_paint() {
        let p = palette(
            b"0 0 Pb\nPn\nPc\n1 g\nPc\n0 g\nPc\n0 0 0 0 k\nPc\n0.75 g\nPc\n\
              Bb\n2 (B&W) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\nPc\n0.25 0 0 0 k\nPc\n\
              0 1 1 0 (Spot A) 0 x\nPc\n0.75 g\nPc\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\nPc\nPc\nPB\n",
        );
        assert!(p.groups.is_empty());
        assert_eq!(
            p.swatches,
            vec![
                color("Gray K=0", Color::gray(0.0), false, false),
                color("Gray K=100", Color::gray(1.0), false, false),
                color("C=0 M=0 Y=0 K=0", Color::cmyk(0.0, 0.0, 0.0, 0.0), false, false),
                color("Gray K=25", Color::gray(0.25), false, false),
                Entry::of_paint(Cell::Gradient, "B&W".into()),
                color("C=25 M=0 Y=0 K=0", Color::cmyk(0.25, 0.0, 0.0, 0.0), false, false),
                color("Spot A", Color::cmyk(0.0, 1.0, 1.0, 0.0), true, true),
                color("Gray K=25", Color::gray(0.25), false, false),
                Entry::of_paint(|name| Cell::Pattern(name, Affine::IDENTITY), "Dots".into()),
            ]
        );
        // RGB and global process colours too.
        let p = palette(b"0 0 Pb\n0 0 0 0 1 0.5 0 Xa\nPc\n0 0.5 1 0 1 0.5 0 (Brand) 0 1 Xk\nPc\nPB\n");
        assert_eq!(p.swatches.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["R=255 G=128 B=0", "Brand"]);
    }

    /// Named and unnamed swatches in one palette: the named ones keep their names, and built-in
    /// swatches are still left out.
    #[test]
    fn named_swatches_keep_their_names_beside_unnamed_ones() {
        let p = palette(
            b"0 0 Pb\n1 1 1 1 ([Registration]) 0 Xs\n([Registration])\nPc\n0 0 0 1 k\n(Black)\nPc\n0 0 0 0.5 k\nPc\n\
              1 (Greys) 1 Pg\n0.4 g\n(Mid)\nPc\n0.4 g\nPc\nPB\n",
        );
        assert_eq!(p.swatches.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Black", "C=0 M=0 Y=0 K=50"]);
        let groups: Vec<(&str, Vec<&str>)> = p.groups.iter().map(|(n, s)| (n.as_str(), s.iter().map(|e| e.name.as_str()).collect())).collect();
        assert_eq!(groups, [("Greys", vec!["Mid", "Gray K=60"])]);
    }

    /// No more than `MAX_SWATCHES` swatches, counted across the colour groups.
    #[test]
    fn swatches_are_capped_across_groups() {
        let mut data = b"0 0 Pb\n".to_vec();
        for i in 0..MAX_SWATCHES / 1000 + 1 {
            data.extend(format!("1 (G{i}) 1 Pg\n").as_bytes());
            data.extend("0.5 g\nPc\n".repeat(1000).as_bytes());
        }
        data.extend(b"PB\n");
        let p = palette(&data);
        assert_eq!(p.groups.len(), MAX_SWATCHES / 1000 + 1);
        assert_eq!(p.swatches.len() + p.groups.iter().map(|(_, s)| s.len()).sum::<usize>(), MAX_SWATCHES);
        assert!(p.groups.last().is_some_and(|(_, s)| s.is_empty()));
    }
}
