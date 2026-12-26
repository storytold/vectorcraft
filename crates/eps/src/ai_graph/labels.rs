//! The character styles of a live graph's labels, as its records give them (version 7 specification,
//! appendix A.3): a customization names the kind of label and says that it sets a paint style or a
//! character style, and the drawn labels show which. A graph keeps one style for the numbers on its
//! value axes, one for the names of its categories and one for its legend, so the labels of a kind have
//! to be drawn alike.

use std::collections::HashSet;
use std::fmt::Write;

use craft_geom::Rect;
use vectorcraft_color::Paint;
use vectorcraft_doc::{
    CharStyle, GraphKind, GraphSpec, JustificationOptions, Justify, LabelStyles, Node, NodeKind, TextKind, TextObject, ValueAxisSide,
};

use super::{EDGE, END_CUSTOM, Records, as_drawn, columns_per_series, default_labels, real};

/// The kinds of a graph's labels: the numbers on its value axes, the names of its categories, and the
/// text of its legend.
pub(crate) const VALUES: usize = 0;
pub(crate) const CATEGORIES: usize = 1;
pub(crate) const LEGEND: usize = 2;

/// Something for each kind of label, in the order of [`VALUES`], [`CATEGORIES`] and [`LEGEND`].
pub(crate) type PerKind<T> = [T; 3];

/// Most different styles the labels of one graph are told apart by.
const MAX_STYLES: usize = 64;

/// The smallest difference, in points, between a leading and 120% of the size it goes with that the
/// readers tell from the automatic leading.
const LEADING_APART: f64 = 1e-3;

/// The label styles a graph keeps, for its records.
pub(super) struct Kept {
    styles: PerKind<Option<CharStyle>>,
    /// The legend's fill is its own ([`LabelStyles::legend_fill_is_own`]).
    legend_filled: bool,
    /// The axes with value labels (`Gi`): the left and the right one, in a scatter graph the bottom one too.
    axes: &'static [i64],
}

/// The label styles graph `n` keeps in its data `g`, `Some(None)` when it keeps none, or none but the ones
/// a graph draws by default that the records don't give ([`default_labels`]), as when they overprint. `None`
/// when the records can't give them back ([`given`]).
pub(super) fn kept(n: &Node, g: &GraphSpec) -> Option<Option<Kept>> {
    given(n, g).or_else(|| default_labels(&LabelStyles { axis_rows: None, ..g.label_styles.clone() }).then_some(None))
}

/// The label styles the records of graph `n` with data `g` give, `Some(None)` when it keeps none. `None` when
/// they can't give one: label formatting other than a character style, a style the version 7
/// form doesn't hold ([`held`]), a legend whose fill the graph picks for each wedge, or labels that aren't
/// drawn in the styles the graph keeps ([`drawn_styles`]), as when it draws none of a kind.
fn given(n: &Node, g: &GraphSpec) -> Option<Option<Kept>> {
    let LabelStyles { values, categories, legend, legend_fill_set, .. } = &g.label_styles;
    let rest = LabelStyles {
        values: None,
        categories: None,
        legend: None,
        legend_fill_set: *legend_fill_set && legend.is_none(),
        axis_rows: None,
        axis_fold_angle: None,
        ring_fold_angle: None,
        ..g.label_styles.clone()
    };
    let styles = [values.clone(), categories.clone(), legend.clone()];
    (rest == LabelStyles::default() && styles.iter().flatten().all(held)).then_some(())?;
    let styled = styles.each_ref().map(Option::is_some);
    if styled == [false; 3] {
        return Some(None);
    }
    (legend.is_none() || !g.picks_legend_fill()).then_some(())?;
    (drawn_styles(n, g, styled, &|c| c.extras().series_index.is_some())? == styles).then_some(())?;
    let axes: &'static [i64] = if g.kind == GraphKind::Scatter { &[1, 2, 4] } else { &[2, 4] };
    Some(Some(Kept { styles, legend_filled: g.label_styles.legend_fill_is_own(), axes }))
}

/// Whether the text operators of the version 7 form give style `st` whole, and the readers read them back
/// as it: a font, a size, a leading, a whole tracking, scales, a baseline shift and one solid fill.
fn held(st: &CharStyle) -> bool {
    let plain = CharStyle {
        font_family: st.font_family.clone(),
        font_style: st.font_style.clone(),
        file_font_id: st.file_font_id,
        font_version: st.font_version.clone(),
        font_postscript: st.font_postscript.clone(),
        size: st.size,
        leading: st.leading,
        tracking: st.tracking,
        h_scale: st.h_scale,
        v_scale: st.v_scale,
        baseline_shift: st.baseline_shift,
        fill: st.fill.clone(),
        // The version 7 form gives no type a language, and a label is written as other type is.
        language: st.language.clone(),
        ..CharStyle::default()
    };
    *st == plain
        && within_limits(st)
        && matches!(st.fill, Paint::Solid { .. })
        && st.tracking.fract() == 0.0
        && st.leading.is_none_or(|l| (l - 1.2 * st.size).abs() >= LEADING_APART)
}

/// Whether a graph draws its labels in style `st` as it is: it holds a label's size, leading, tracking,
/// scales and stroke weight, and the length of its font's names, within these limits.
fn within_limits(st: &CharStyle) -> bool {
    (0.1..=1296.0).contains(&st.size)
        && st.leading.is_none_or(|l| (0.1..=5000.0).contains(&l))
        && (-1000.0..=10_000.0).contains(&st.tracking)
        && [st.h_scale, st.v_scale].iter().all(|s| (1.0..=10_000.0).contains(s))
        && (0.0..=1000.0).contains(&st.stroke_width)
        && st.baseline_shift.is_finite()
        && [&st.font_family, &st.font_style].iter().all(|f| f.chars().count() <= 256)
}

/// The character style of each kind of label `styled` asks for, as drawn in the art `art` of graph `g`
/// outside its series' groups (the members `series` picks). A label is told by its text and its place:
/// a number between the text an axis puts around its values, a category's name or a series' name.
///
/// `None` when a graph drawn again would look different: a kind has no labels or labels in more than one
/// style, some text is none of the graph's labels, or a label of such a kind isn't upright point type
/// drawn as [`label_style`] says.
pub(crate) fn drawn_styles(art: &Node, g: &GraphSpec, styled: PerKind<bool>, series: &dyn Fn(&Node) -> bool) -> Option<PerKind<Option<CharStyle>>> {
    let texts = Texts::of(g);
    // The different styles of the labels, each with the kinds the labels may be of.
    let mut found: Vec<(PerKind<bool>, CharStyle)> = vec![];
    let mut stack: Vec<(&Node, bool)> = art.children().into_iter().flatten().filter(|c| !series(c)).map(|c| (&**c, true)).collect();
    while let Some((n, shown)) = stack.pop() {
        let shown = shown && as_drawn(n) && !matches!(n.kind, NodeKind::Group { clip: true, .. });
        if let NodeKind::Text(t) = &n.kind
            && t.runs.iter().any(|r| r.text.chars().any(|c| !c.is_whitespace()))
        {
            let kinds = texts.kinds(t)?;
            if kinds.iter().zip(styled).any(|(may, styled)| *may && styled) {
                let label = (kinds, label_style(n, t).filter(|_| shown && texts.aligned(kinds, t))?);
                if !found.contains(&label) {
                    (found.len() < MAX_STYLES).then_some(())?;
                    found.push(label);
                }
            }
        }
        stack.extend(n.children().into_iter().flatten().map(|c| (&**c, shown)));
    }
    let mut styles: PerKind<Option<CharStyle>> = Default::default();
    for (kind, slot) in styles.iter_mut().enumerate().filter(|(kind, _)| styled.get(*kind) == Some(&true)) {
        let of = |alone: bool| {
            let may = move |kinds: &PerKind<bool>| kinds.get(kind) == Some(&true) && (!alone || kinds.iter().filter(|k| **k).count() == 1);
            found.iter().filter(move |(kinds, _)| may(kinds)).map(|(_, st)| st)
        };
        // Text that may be of two kinds counts only for a kind without labels of its own.
        let mut own = of(true).chain(of(true).next().is_none().then(|| of(false)).into_iter().flatten());
        let first = own.next()?;
        own.all(|st| st == first).then_some(())?;
        *slot = Some(first.clone());
    }
    let fits = |(kinds, st): &(PerKind<bool>, CharStyle)| {
        kinds.iter().zip(&styles).any(|(may, style)| *may && style.as_ref().is_none_or(|style| style == st))
    };
    found.iter().all(fits).then_some(())?;
    Some(styles)
}

/// The texts of a graph's labels, and the plot they are around.
struct Texts<'a> {
    kind: GraphKind,
    plot: Rect,
    /// The value axis is on the right too, or there alone.
    right: bool,
    /// The legend is in the wedges of a pie graph.
    in_wedges: bool,
    /// What goes before and after the numbers of the left axis and of the right one.
    around: [(&'a str, &'a str); 2],
    categories: HashSet<String>,
    series: HashSet<String>,
}

impl<'a> Texts<'a> {
    fn of(g: &'a GraphSpec) -> Self {
        // A `|` in a name starts a new line.
        let lines = |name: &String| name.replace('|', "\n");
        Texts {
            kind: g.kind,
            plot: g.rect.inflate(EDGE, EDGE),
            right: g.value_axis != ValueAxisSide::Left,
            in_wedges: g.kind == GraphKind::Pie && g.pie_legend_in_wedges,
            around: [(&g.prefix, &g.suffix), (&g.right_prefix, &g.right_suffix)],
            categories: if g.kind == GraphKind::Scatter { HashSet::new() } else { g.categories.iter().map(lines).collect() },
            series: g.series.iter().step_by(columns_per_series(g.kind)).map(lines).collect(),
        }
    }

    /// The kinds of label text `t` may be, by its words, and where these are of two kinds by its place:
    /// category names are below the plot, and legends right of it or above it. A number is a value label
    /// only beside the plot, no more than its size above or below it, or in a scatter graph below the plot.
    /// `None` when it is none of them.
    fn kinds(&self, t: &TextObject) -> Option<PerKind<bool>> {
        let words = t.plain_text();
        let words = words.strip_suffix('\n').unwrap_or(&words);
        let (at, r) = (t.xf.translation(), self.plot);
        let across = (r.x0..=r.x1).contains(&at.x);
        let below = across && at.y > r.y1;
        // The numbers below a scatter graph have no text around them.
        let bare = self.kind == GraphKind::Scatter && below && number(words, "", "");
        let size = t.runs.iter().map(|r| r.style.size).fold(0.0, f64::max);
        let level = !across && (r.y0 - size..=r.y1 + size).contains(&at.y);
        let mut value = bare || self.kind != GraphKind::Pie && level && self.around.iter().any(|(before, after)| number(words, before, after));
        let mut category = self.categories.contains(words);
        let mut legend = self.series.contains(words);
        if value && category {
            (value, category) = (!across, across);
        }
        if category && legend && self.kind != GraphKind::Pie {
            (category, legend) = (below, !below);
        }
        if value && legend {
            let beside = at.x > r.x1;
            value = at.x < r.x0 || below || (beside && self.right);
            legend = !value || beside;
        }
        (value || category || legend).then_some([value, category, legend])
    }

    /// Whether the lines of label `t`, which may be of `kinds`, are aligned as a graph aligns those of one of
    /// them: category names and a legend in wedges on their middle, and another legend on the left. A graph
    /// draws its values in one line, and a label of one line has none to align.
    fn aligned(&self, [_, category, legend]: PerKind<bool>, t: &TextObject) -> bool {
        let all = |justify| t.paragraph_styles().iter().all(|p| p.justify == justify);
        one_line(t) || category && all(Justify::Center) || legend && all(if self.in_wedges { Justify::Center } else { Justify::Left })
    }
}

/// Whether label `t` has one line, a line break at its end aside.
fn one_line(t: &TextObject) -> bool {
    !t.plain_text().trim_end_matches('\n').contains('\n')
}

/// Whether `words` is a number, with separators or without, between `before` and `after`.
fn number(words: &str, before: &str, after: &str) -> bool {
    words.strip_prefix(before).and_then(|w| w.strip_suffix(after)).is_some_and(|w| {
        let digits: String = w.chars().filter(|c| !matches!(c, ',' | ' ' | '\u{a0}')).map(|c| if c == '\u{2212}' { '-' } else { c }).collect();
        digits.contains(|c: char| c.is_ascii_digit()) && digits.parse::<f64>().is_ok()
    })
}

/// The character style of label `t`, the type of object `n`: upright point type at its own size, its
/// characters in one style that a graph draws as it is ([`within_limits`]), painted with solid colors,
/// and no paint of the object's own. `None` for other type.
fn label_style(n: &Node, t: &TextObject) -> Option<CharStyle> {
    let [a, b, c, d, ..] = t.xf.as_coeffs();
    let upright = [a - 1.0, b, c, d - 1.0].iter().all(|v| v.abs() <= 1e-6);
    let own_paint = n.appearance.items.iter().any(|item| item.visible() && !item.paint().is_none());
    (upright && !own_paint && !t.vertical && matches!(t.kind, TextKind::Point)).then_some(())?;
    // A line break has a style of its own in some files, and nothing shows it.
    let mut runs = t.runs.iter().filter(|r| r.text.chars().any(|c| !c.is_control()));
    let style = stroked_as_shown(&runs.next()?.style);
    let solid = |p: &Paint| matches!(p, Paint::Solid { .. } | Paint::None);
    lines_as_drawn(t, &style).then_some(())?;
    (within_limits(&style) && solid(&style.fill) && solid(&style.stroke)).then_some(())?;
    runs.all(|r| stroked_as_shown(&r.style) == style).then_some(style)
}

/// Whether the paragraphs of label `t`, in style `st`, place its lines as a graph without paragraph formatting
/// for its labels does: without indents or a list, and between lines without added space and, for the
/// automatic leading, with its default share of the size.
fn lines_as_drawn(t: &TextObject, st: &CharStyle) -> bool {
    let default = JustificationOptions::default().auto_leading;
    let one_line = one_line(t);
    t.paragraph_styles().iter().all(|p| {
        let spaced = p.space_before != 0.0 || p.space_after != 0.0 || (st.leading.is_none() && p.justification.auto_leading != default);
        [p.left_indent, p.right_indent, p.first_line_indent] == [0.0; 3] && p.list.is_none() && (one_line || !spaced)
    })
}

/// `st` without the settings of a stroke it doesn't draw, which the version 7 form gives every character.
fn stroked_as_shown(st: &CharStyle) -> CharStyle {
    if st.has_stroke() {
        return st.clone();
    }
    let CharStyle { stroke, stroke_width, overprint_stroke, stroke_cap, stroke_join, stroke_miter_limit, stroke_dash, stroke_align, .. } =
        CharStyle::default();
    CharStyle { stroke, stroke_width, overprint_stroke, stroke_cap, stroke_join, stroke_miter_limit, stroke_dash, stroke_align, ..st.clone() }
}

impl Records {
    /// Whether the records give label styles ([`Self::style_labels`]).
    pub(crate) fn styles_labels(&self) -> bool {
        self.labels.is_some()
    }

    /// Whether `as_text` holds for all type of graph `n` when the records give label styles. A writer asks
    /// it whether it writes the type as text, since the reader takes the styles from the labels.
    pub(crate) fn labels_as_text(&self, n: &Node, as_text: &dyn Fn(&Node, &TextObject) -> bool) -> bool {
        fn all(n: &Node, as_text: &dyn Fn(&Node, &TextObject) -> bool) -> bool {
            let own = if let NodeKind::Text(t) = &n.kind { as_text(n, t) } else { true };
            own && n.children().into_iter().flatten().all(|c| all(c, as_text))
        }
        !self.styles_labels() || all(n, as_text)
    }

    /// Add the customizations that style the graph's labels, when it keeps character styles for them: for
    /// each kind its fill (`1 Gp`) and its character style (`10 Gp`), of every number on each value axis
    /// (`Gx`'s target 13), every category's name (20) or the whole legend (15). `ops` gives the operators of
    /// a style's fill, and its font and size (`Tf`). A legend whose black fill is the default has a character
    /// style alone.
    pub(crate) fn style_labels(&mut self, mut ops: impl FnMut(&CharStyle) -> (String, String)) {
        let Some(Kept { styles, legend_filled, axes }) = self.labels.take() else { return };
        if self.head.ends_with(END_CUSTOM) {
            self.head.truncate(self.head.len() - END_CUSTOM.len());
        } else {
            self.head.push_str("%_2 Gt\n");
        }
        for (kind, st) in styles.iter().enumerate() {
            let Some(st) = st else { continue };
            let targets = match kind {
                VALUES => axes.iter().map(|axis| format!("%_{axis} Gi\n%_13 0 Gx\n%_GX\n")).collect(),
                CATEGORIES => String::from("%_20 0 Gx\n%_GX\n"),
                _ => String::from("%_15 0 Gx\n%_GX\n"),
            };
            let (fill, font) = ops(st);
            for line in fill.lines().chain(["0 O", "0 Tr"]).chain(font.lines()) {
                let _ = writeln!(self.head, "%_{line}");
            }
            let _ = writeln!(self.head, "%_{} Ts\n%_{} {} Tz", real(st.baseline_shift), real(st.h_scale), real(st.v_scale));
            let _ = writeln!(self.head, "%_{} Tt\n%_1 TA", real(st.tracking));
            let _ = writeln!(self.head, "%_{} 0 Tl", real(st.leading.unwrap_or(1.2 * st.size)));
            if kind != LEGEND || legend_filled {
                // `fillStyle`: 0 black or white, 1 process, 3 custom color.
                let style = match fill.split_whitespace().next_back() {
                    Some("g") => 0,
                    Some("k" | "Xa") => 1,
                    _ => 3,
                };
                let _ = write!(self.head, "%_1 0 {style} 0 0 Gf\n%_1 Gp\n{targets}");
            }
            let _ = write!(self.head, "%_10 Gp\n{targets}");
        }
        self.head.push_str(END_CUSTOM);
    }
}

/// Graphs with labels, for the writers' tests.
#[cfg(test)]
pub(super) mod sample {
    use std::sync::Arc;

    use kurbo::Point;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, Document, GraphKind, GraphSpec, LabelRows, LabelStyles, Node, NodeKind, ParaStyle, TextObject, ValueAxisSide};

    use super::super::{columns_per_series, sample};

    /// Upright point type `text` at `x`, `y` in style `st`.
    pub(super) fn label(doc: &mut Document, (x, y): (f64, f64), text: &str, st: &CharStyle) -> Arc<Node> {
        Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, y), text, st.clone())))))
    }

    /// The labels of graph `g` of each kind it keeps a character style for, in that style: 0 and 5 on each
    /// value axis, in a scatter graph below the plot too, the category names below the plot, and the series
    /// names beside it.
    pub(in super::super) fn drawn(doc: &mut Document, g: &GraphSpec) -> Vec<Arc<Node>> {
        let (r, styles) = (g.rect, g.label_styles.clone());
        let mut out = vec![];
        if let Some(st) = &styles.values {
            for value in [0.0, 5.0] {
                let y = r.y1 - 10.0 * value;
                if g.value_axis != ValueAxisSide::Right {
                    out.push(label(doc, (r.x0 - 6.0, y), &format!("{}{value}{}", g.prefix, g.suffix), st));
                }
                if g.value_axis != ValueAxisSide::Left {
                    out.push(label(doc, (r.x1 + 6.0, y), &format!("{}{value}{}", g.right_prefix, g.right_suffix), st));
                }
                if g.kind == GraphKind::Scatter {
                    out.push(label(doc, (r.x0 + 10.0 * value, r.y1 + 14.0), &value.to_string(), st));
                }
            }
        }
        for (c, name) in g.categories.iter().enumerate().filter(|(_, name)| !name.is_empty()) {
            if let Some(st) = &styles.categories {
                out.push(label(doc, (r.x0 + 20.0 + 60.0 * c as f64, r.y1 + 14.0), name, st));
            }
        }
        for (s, name) in g.series.iter().step_by(columns_per_series(g.kind)).enumerate() {
            if let Some(st) = &styles.legend {
                out.push(label(doc, (r.x1 + 26.0, r.y0 + 8.0 + 12.0 * s as f64), name, st));
            }
        }
        out
    }

    /// A character style of size `size`, filled with `fill`, every setting the records give set.
    pub(super) fn style(size: f64, fill: Color) -> CharStyle {
        CharStyle {
            size,
            leading: Some(size * 1.5),
            tracking: 25.0,
            h_scale: 125.0,
            v_scale: 50.0,
            baseline_shift: 1.5,
            fill: Paint::solid(fill),
            ..CharStyle::default()
        }
    }

    fn of(kind: GraphKind, f: &dyn Fn(&mut GraphSpec)) -> Document {
        let mut g = sample::spec(kind);
        f(&mut g);
        sample::document(g)
    }

    /// A style of its own for the values, the categories and the legend.
    fn all(g: &mut GraphSpec) {
        g.label_styles.values = Some(style(8.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)));
        g.label_styles.categories = Some(style(10.0, Color::cmyk(0.0, 0.0, 1.0, 0.5)));
        g.label_styles.legend = Some(style(6.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    }

    /// Graphs with labels in styles of their own, which the records give.
    pub(in super::super) fn kept() -> Vec<(&'static str, Document)> {
        vec![
            ("labels of each kind in a style of their own", of(GraphKind::Column, &all)),
            ("value labels in the style type has by default", of(GraphKind::Line, &|g| g.label_styles.values = Some(CharStyle::default()))),
            (
                "value labels with a dictionary language",
                of(GraphKind::Column, &|g| {
                    g.label_styles.values = Some(CharStyle { language: Some("fr-FR".into()), ..CharStyle::default() });
                }),
            ),
            ("a legend in black", of(GraphKind::Area, &|g| g.label_styles.legend = Some(CharStyle { size: 7.0, ..CharStyle::default() }))),
            (
                "value labels with text around them on both axes, beside painted axis lines",
                of(GraphKind::Column, &|g| {
                    all(g);
                    (g.value_axis, g.label_styles.categories) = (ValueAxisSide::Both, None);
                    (g.prefix, g.suffix, g.right_prefix, g.right_suffix) = ("$".into(), " k".into(), "+".into(), "%".into());
                    g.label_styles.axis_rows = Some(super::super::axis_rows(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.25)), 2.0));
                }),
            ),
            (
                "a legend and categories named by numbers",
                of(GraphKind::StackedColumn, &|g| {
                    all(g);
                    (g.series, g.categories) = (vec!["2024".into(), "2025".into()], vec!["1".into(), "2".into(), "3".into()]);
                }),
            ),
            (
                "the labels of a pie graph",
                of(GraphKind::Pie, &|g| {
                    all(g);
                    g.label_styles.values = None;
                }),
            ),
            (
                "the labels of a pie graph with a painted legend in its wedges",
                of(GraphKind::Pie, &|g| {
                    all(g);
                    (g.pie_legend_in_wedges, g.label_styles.values, g.label_styles.categories) = (true, None, None);
                }),
            ),
            (
                "the labels of a scatter graph",
                of(GraphKind::Scatter, &|g| {
                    all(g);
                    g.label_styles.categories = None;
                }),
            ),
            (
                "the labels of a scatter graph with text around the numbers of both side axes",
                of(GraphKind::Scatter, &|g| {
                    all(g);
                    (g.value_axis, g.label_styles.categories) = (ValueAxisSide::Both, None);
                    (g.prefix, g.right_prefix) = ("$".into(), "+".into());
                }),
            ),
        ]
    }

    /// Graphs whose label formatting the records can't give.
    pub(in super::super) fn unkept() -> Vec<(&'static str, Document)> {
        let values = |f: &dyn Fn(&mut LabelStyles)| {
            of(GraphKind::Column, &|g| {
                g.label_styles.values = Some(style(8.0, Color::BLACK));
                f(&mut g.label_styles);
            })
        };
        // Drawn in another style than the graph keeps.
        let mut resized = values(&|_| {});
        sample::edit_graphs(&mut resized, &|g| g.label_styles.values = Some(style(9.0, Color::BLACK)));
        let mut undrawn = sample::document(sample::spec(GraphKind::Column));
        sample::edit_graphs(&mut undrawn, &|g| g.label_styles.values = Some(style(8.0, Color::BLACK)));
        vec![
            ("a label style no label shows", undrawn),
            ("labels drawn in another style than the graph keeps", resized),
            ("a paragraph setting of the labels", values(&|l| l.values_para = Some(ParaStyle::default()))),
            ("an object paint of the labels", values(&|l| l.values_rows = Some(LabelRows::default()))),
            (
                "stroked labels",
                values(&|l| l.values = Some(CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..CharStyle::default() })),
            ),
            (
                "a legend whose fill the graph picks for each wedge",
                of(GraphKind::Pie, &|g| (g.pie_legend_in_wedges, g.label_styles.legend) = (true, Some(CharStyle::default()))),
            ),
        ]
    }

    /// `l` without the character styles of the labels, which [`same`] compares.
    pub(in super::super) fn without_styles(l: &LabelStyles) -> LabelStyles {
        LabelStyles { values: None, categories: None, legend: None, legend_fill_set: false, ..l.clone() }
    }

    /// Whether `read` gives each kind of label the style `written` does, by the settings the records hold.
    pub(in super::super) fn same(written: &LabelStyles, read: &LabelStyles) -> bool {
        let settings = |st: &Option<CharStyle>| {
            st.as_ref().map(|st| {
                let near = |v: f64| (v * 1000.0).round();
                let numbers = [st.size, st.tracking, st.h_scale, st.v_scale, st.baseline_shift].map(near);
                (st.font_family.clone(), st.font_style.clone(), numbers, st.leading.map(near), st.fill.clone(), st.has_stroke())
            })
        };
        let all = |l: &LabelStyles| [&l.values, &l.categories, &l.legend].map(settings);
        all(written) == all(read) && written.legend_fill_is_own() == read.legend_fill_is_own()
    }
}

#[cfg(test)]
mod tests {
    use kurbo::Affine;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Document, ParaStyle};

    use super::super::{Designs, records, sample as graphs};
    use super::*;

    /// The records style the values of each value axis by their paint and their character style, and a
    /// legend in the default black by its character style alone, in one list of customizations. A label not
    /// written as text leaves no label to take a style from.
    #[test]
    fn label_styles_go_in_the_list_of_customizations() {
        let mut doc = Document::new(400.0, 300.0);
        let mut g = graphs::spec(GraphKind::Column);
        let st = CharStyle { size: 9.0, leading: Some(11.0), ..CharStyle::default() };
        (g.label_styles.values, g.label_styles.legend) = (Some(st.clone()), Some(st));
        let n = graphs::graph(&mut doc, g);
        let mut r = records(&n, Affine::IDENTITY, false, &mut Designs::new(&doc), None).expect("records");
        assert!(r.styles_labels() && r.labels_as_text(&n, &|_, _| true));
        assert!(!r.labels_as_text(&n, &|_, t| t.plain_text() != "West"), "one label as outlines");
        r.style_labels(|_| ("0 g\n".into(), "/_Font 9 7 2 Tf\n".into()));
        let list = r.head.split_once("%_GC\n").map(|(_, list)| list.lines().collect::<Vec<_>>().join(" ")).expect("a table");
        let text = "%_0 g %_0 O %_0 Tr %_/_Font 9 7 2 Tf %_0 Ts %_100 100 Tz %_0 Tt %_1 TA %_11 0 Tl";
        let values = "%_2 Gi %_13 0 Gx %_GX %_4 Gi %_13 0 Gx %_GX";
        assert_eq!(list, format!("%_2 Gt {text} %_1 0 0 0 0 Gf %_1 Gp {values} %_10 Gp {values} {text} %_10 Gp %_15 0 Gx %_GX %_GT"));
        let plain = graphs::graph(&mut doc, graphs::spec(GraphKind::Column));
        let r = records(&plain, Affine::IDENTITY, false, &mut Designs::new(&doc), None).expect("records");
        assert!(!r.styles_labels() && r.labels_as_text(&plain, &|_, _| false), "no label style");
    }

    /// Text that is the name of a category and of a series can be a label of either in a pie graph, and has any
    /// style when only one kind is styled and another label shows its style. Its styles are told apart up to a
    /// limit.
    #[test]
    fn labels_of_two_kinds_have_a_limit_of_styles() {
        let mut g = graphs::spec(GraphKind::Pie);
        (g.categories, g.series) = (vec!["A".into(), "B".into()], vec!["A".into()]);
        for (count, read) in [(MAX_STYLES - 1, true), (MAX_STYLES, false)] {
            let mut doc = Document::new(400.0, 300.0);
            let own = CharStyle { size: 5.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
            let mut labels = vec![sample::label(&mut doc, (120.0, 264.0), "B", &own)];
            labels.extend((0..count).map(|i| sample::label(&mut doc, (326.0, 100.0), "A", &CharStyle { size: 6.0 + i as f64, ..own.clone() })));
            let art = Node::group(doc.alloc_id(), labels);
            let styles = drawn_styles(&art, &g, [false, true, false], &|_| false);
            assert_eq!(styles, read.then_some([None, Some(own), None]), "{count}");
        }
    }

    /// The space around the paragraph of a label of one line moves nothing, and between the lines of a label it
    /// does, so a graph drawn again would look different, as it would with an indent. So does an alignment of
    /// the lines other than the one a graph gives a category's.
    #[test]
    fn labels_spaced_or_indented_by_their_paragraph_give_no_style() {
        let mut g = graphs::spec(GraphKind::Column);
        g.categories = vec!["Q1".into(), "North|East".into()];
        let styles = |text: &str, f: &dyn Fn(&mut ParaStyle)| {
            let mut doc = Document::new(400.0, 300.0);
            let mut t = TextObject::point(kurbo::Point::new(120.0, 264.0), text, CharStyle::default());
            t.para.justify = Justify::Center;
            f(&mut t.para);
            let label = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            let art = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(label)]);
            drawn_styles(&art, &g, [false, true, false], &|_| false)
        };
        let kept = Some([None, Some(CharStyle::default()), None]);
        for (text, spaced) in [("Q1", kept.clone()), ("North\nEast", None)] {
            assert_eq!(styles(text, &|_| {}), kept, "{text}");
            assert_eq!(styles(text, &|p| p.justify = Justify::Left), spaced, "{text}: alignment");
            assert_eq!(styles(text, &|p| p.space_before = 6.0), spaced, "{text}: space");
            assert_eq!(styles(text, &|p| p.justification.auto_leading = 150.0), spaced, "{text}: leading");
            assert_eq!(styles(text, &|p| p.left_indent = 6.0), None, "{text}: indent");
        }
    }
}
