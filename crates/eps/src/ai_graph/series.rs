//! The fill and stroke a live graph keeps for a series, as its records give them (version 7 specification,
//! appendix A.3): a customization names the series (`Gl`) and the part of it (`Gx`: 2 all of it with its
//! legend, 6 its marks and its legend's mark), and says that it sets a paint style (`1 Gp`), which the paint
//! operators and `Gf` give. A series in the paint the graph draws it in by default has none, and neither has one with a
//! gradient, as a paint style is black or white, a process or custom color or a pattern (`Gf`'s styles 0 to 3), or in the
//! Windows version 4.0 alone a blend (4).

use std::fmt::Write;

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    ColorMode, FILLED_LINE_OUTLINE_WIDTH, GraphKind, GraphSpec, MAX_GRAPH_SERIES, SERIES_LINE_WIDTH, SeriesPaint, StrokeLayer, default_gray,
    default_series_color,
};

use super::inks::writes_pattern;
use super::{EditingForm, Records, columns_per_series, default_fill, draws_design, draws_lines, ink_style};
use crate::ai_ops::{dash_fits, line_style};

/// Most customizations one graph applies.
pub(crate) const MAX_CUSTOMIZATIONS: usize = 4096;

/// Each series has at most a graph style, a column design, a mark design and two paint styles, and the axis lines and
/// labels of a graph have fewer than 64 customizations.
const _: () = assert!(5 * MAX_GRAPH_SERIES + 64 <= MAX_CUSTOMIZATIONS);

/// Longest name in bytes of a swatch that a series' customization uses. A series with a longer one has none.
pub(crate) const MAX_SWATCH_NAME: usize = 255;

/// The paint style a customization sets: the fill with its overprint, and the stroke.
#[derive(Debug)]
struct Look {
    fill: Option<(Paint, bool)>,
    stroke: Option<StrokeLayer>,
}

/// The paint a graph keeps for one series, in the parts its customizations set it for.
#[derive(Debug)]
pub(super) struct SeriesLook {
    /// `Gl`: the first of the series' columns, 0 the first one with values.
    column: usize,
    /// All of the series with its legend (target 2). `None` for lines the graph draws by default.
    whole: Option<Look>,
    /// The marks of a series drawn as lines, and its legend's (target 6).
    marks: Option<Look>,
}

/// The series paint customizations and whether they leave out any series paint.
/// A series drawn by default or with a graph design needs no paint customization. `form` as in [`super::records`].
pub(super) fn looks(g: &GraphSpec, series: usize, mode: ColorMode, form: Option<&EditingForm>) -> (Vec<SeriesLook>, bool) {
    let mut left_out = false;
    let looks = (0..series).filter_map(|s| series_look(g, s, mode, form, &mut left_out)).collect();
    (looks, left_out)
}

fn series_look(g: &GraphSpec, s: usize, mode: ColorMode, form: Option<&EditingForm>, left_out: &mut bool) -> Option<SeriesLook> {
    let slot = g.series_paints.get(s)?;
    (!draws_design(g, s)).then_some(())?;
    let kind = g.series_kind(s);
    let lines = draws_lines(kind);
    let filled_lines = lines && g.filled_lines;
    let mark_width = kind.default_mark_stroke_width();
    let width = slot.stroke_width.unwrap_or(mark_width);
    let stroke_left_out = if filled_lines {
        (slot.fill.is_some() || slot.stroke_style.is_some()) && !(width > 0.0 && width.is_finite())
    } else {
        !lines && width <= 0.0
    };
    *left_out |= stroke_left_out && slot.stroke.as_ref().is_some_and(|p| !p.is_none());
    let cmyk = (mode == ColorMode::Cmyk).then_some(0.0);
    (!default_look(s, slot, (kind, filled_lines), cmyk)).then_some(())?;
    let held = |p: &Paint| match p {
        Paint::None => true,
        Paint::Solid { swatch, .. } => swatch.as_ref().is_none_or(|name| name.len() <= MAX_SWATCH_NAME),
        Paint::Pattern { .. } => writes_pattern(p, form),
        Paint::Gradient(_) => false,
    };
    if !slot.fill.iter().chain(&slot.stroke).all(held) {
        *left_out = true;
        return None;
    }
    let default = || Paint::solid(default_series_color(s, mode));
    let filled = |paint: Paint| (!paint.is_none()).then_some((paint, slot.fill_overprint));
    let fill = filled(slot.fill.clone().unwrap_or_else(default));
    let line = |paint: Paint, width: f64| StrokeLayer { overprint: slot.stroke_overprint, ..StrokeLayer::new(paint, width) };
    // The series' own stroke, or the one the graph draws a part with: `paint`, `width` points wide.
    let stroke = |paint: Paint, width: f64| {
        let mut st = line(slot.stroke.clone().unwrap_or(paint), slot.stroke.as_ref().and(slot.stroke_width).unwrap_or(width));
        if let Some(style) = slot.stroke.as_ref().and(slot.stroke_style.as_ref()) {
            style.apply(&mut st);
        }
        (!st.paint.is_none() && st.width > 0.0 && st.width.is_finite()).then_some(st)
    };
    let mark = stroke(Paint::solid(default_gray(1.0, 0.0, mode)), mark_width);
    let series_line = (lines && !filled_lines && (slot.stroke.is_some() || slot.stroke_overprint))
        .then(|| Look { fill: None, stroke: stroke(default(), SERIES_LINE_WIDTH) });
    // Either stroke that uses the series' paint carries its dash style.
    let styled_stroke = slot.stroke.as_ref().and(mark.as_ref().or_else(|| series_line.as_ref().and_then(|look| look.stroke.as_ref())));
    if styled_stroke.is_some_and(|st| !dash_fits(st) || st.dash.as_ref().is_some_and(|d| d.align_corners)) {
        *left_out = true;
        return None;
    }
    let column = s * columns_per_series(g.kind);
    if !lines {
        return Some(SeriesLook { column, whole: Some(Look { fill, stroke: mark }), marks: None });
    }
    let whole = if filled_lines {
        // A band has the color of the series' stroke when the series keeps no fill, and a thin black outline.
        let band = slot.fill.clone().or_else(|| slot.stroke.clone().filter(|p| !p.is_none())).unwrap_or_else(default);
        let outline = line(Paint::solid(default_gray(0.0, 1.0, mode)), FILLED_LINE_OUTLINE_WIDTH);
        Some(Look { fill: filled(band), stroke: Some(outline) })
    } else {
        series_line
    };
    Some(SeriesLook { column, whole, marks: Some(Look { fill, stroke: mark }) })
}

/// Whether `paint` is the default fill of series `s`, comparing gray as the RGB color it shows.
pub(crate) fn default_series_fill(s: usize, paint: &Paint, cmyk: Option<f32>) -> bool {
    match paint {
        Paint::Solid { color: Color::Gray { k }, swatch: None, .. } => default_fill(s, &Paint::solid(Color::rgb(1.0 - k, 1.0 - k, 1.0 - k)), cmyk),
        p => default_fill(s, p, cmyk),
    }
}

/// Whether the paint `slot` of series `s` is the one a graph draws a series of type `kind` in by default: its fill in
/// the series' default color ([`default_series_fill`], which takes `cmyk`), and on its marks the white line of
/// [`GraphKind::default_mark_stroke_width`] or none. A series drawn as lines keeps no stroke then, or an empty one with
/// filled lines (`filled_lines`), whose bands have an outline of their own.
pub(crate) fn default_look(s: usize, slot: &SeriesPaint, (kind, filled_lines): (GraphKind, bool), cmyk: Option<f32>) -> bool {
    if slot.fill_overprint || slot.fill.as_ref().is_some_and(|p| !default_series_fill(s, p, cmyk)) {
        return false;
    }
    if draws_lines(kind) {
        return !slot.stroke_overprint && slot.stroke.as_ref().is_none_or(|p| filled_lines && p.is_none());
    }
    let width = kind.default_mark_stroke_width();
    let Some(paint) = &slot.stroke else { return width == 0.0 || !slot.stroke_overprint };
    let weight = slot.stroke_width.unwrap_or(width);
    if width == 0.0 || paint.is_none() || weight <= 0.0 {
        return width == 0.0 && (paint.is_none() || weight <= 0.0);
    }
    let white = matches!(paint, Paint::Solid { color, swatch: None, .. } if color.to_rgb_uncalibrated() == [1.0; 3]);
    white && (weight - width).abs() < 5e-5 && slot.stroke_style.is_none() && !slot.stroke_overprint
}

impl Records {
    /// Add the customizations that paint the graph's series, for each one that keeps a paint of its own. `color` gives
    /// the operators of a paint, of a stroke when it is told `true`. A series of columns, areas or wedges has one for
    /// all of it; one drawn as lines has one for its lines or bands, and one for its marks. The paint operators stay
    /// set for the customizations after these, so these come after those of the axes and the labels.
    pub(crate) fn paint_series(&mut self, mut color: impl FnMut(&Paint, bool) -> String) {
        let series = std::mem::take(&mut self.series);
        if series.is_empty() {
            return;
        }
        self.open_customizations();
        for SeriesLook { column, whole, marks } in &series {
            let _ = writeln!(self.head, "%_{column} Gl");
            for (look, target) in [(whole, 2), (marks, 6)] {
                let Some(Look { fill, stroke }) = look else { continue };
                let mut set = String::new();
                let (mut fill_style, mut stroke_style) = (0, 0);
                if let Some((paint, overprint)) = fill {
                    let ops = color(paint, false);
                    fill_style = ink_style(&ops);
                    let _ = writeln!(set, "{}\n{} O", ops.trim_end(), u8::from(*overprint));
                }
                if let Some(st) = stroke {
                    let ops = color(&st.paint, true);
                    stroke_style = ink_style(&ops);
                    let _ = writeln!(set, "{}\n{} R", ops.trim_end(), u8::from(st.overprint));
                    line_style(&mut set, st);
                }
                for line in set.lines() {
                    let _ = writeln!(self.head, "%_{line}");
                }
                let [filled, stroked] = [fill.is_some(), stroke.is_some()].map(u8::from);
                let _ = writeln!(self.head, "%_{filled} {stroked} {fill_style} {stroke_style} 0 Gf\n%_1 Gp\n%_{target} 0 Gx\n%_GX");
            }
        }
        self.head.push_str(super::END_CUSTOM);
    }
}

#[cfg(test)]
mod tests {
    use super::super::sample::{by_hand, edit_graphs, kept, painted_in_records, painted_kinds, spec};
    use super::super::{Designs, records};
    use super::*;
    use vectorcraft_color::GradientPaint;
    use vectorcraft_color::gradient::Gradient;
    use vectorcraft_doc::{Dash, Document};

    /// The operators of an RGB paint.
    fn ops(p: &Paint, stroke: bool) -> String {
        let Some(Color::Rgb { r, g, b }) = p.color() else { panic!("an RGB paint: {p:?}") };
        match (r == g && g == b, stroke) {
            (true, true) => format!("{r} G\n"),
            (true, false) => format!("{r} g\n"),
            (false, true) => format!("{r} {g} {b} XA\n"),
            (false, false) => format!("{r} {g} {b} Xa\n"),
        }
    }

    /// The records before the art of the graph in `doc`, without and with the paint of its series; `None` when it has
    /// no records.
    fn heads(doc: &Document) -> Option<[String; 2]> {
        let art = doc.layers[0].children().expect("a layer").first().expect("a graph");
        let mut r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(doc), None)?;
        let before = r.head.clone();
        r.paint_series(ops);
        Some([before, r.head])
    }

    /// The customizations of the graph in `doc`.
    fn customizations(what: &str, doc: &Document) -> String {
        let [_, head] = heads(doc).unwrap_or_else(|| panic!("{what}: records"));
        head.split_once("%_2 Gt\n").unwrap_or_else(|| panic!("{what}: customizations")).1.to_string()
    }

    /// A series of columns, areas or wedges painted by hand has one customization for all of it, and one drawn as lines
    /// has one for its lines or bands and one for its marks. A series without a stroke says so.
    #[test]
    fn each_kind_of_series_painted_by_hand_has_its_customizations() {
        const SET: &str = "0 Gx\n%_GX\n";
        let fill = "%_1 0 0 Xa\n%_1 O\n";
        let line = "%_0 0 1 XA\n%_1 R\n%_3 w 1 J 2 j 4 M [6 3] 1 d\n";
        let green = "%_0 1 0 Xa\n%_0 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n";
        let all = format!("%_0 Gl\n{fill}{line}%_1 1 1 1 0 Gf\n%_1 Gp\n%_2 {SET}%_1 Gl\n{green}%_2 {SET}%_GT\n");
        let marks = format!("{fill}{line}%_1 1 1 1 0 Gf\n%_1 Gp\n%_6 {SET}");
        let lines = |west: usize| {
            let none = format!("%_0 0 0 0 0 Gf\n%_1 Gp\n%_2 {SET}");
            format!("%_0 Gl\n{line}%_0 1 0 1 0 Gf\n%_1 Gp\n%_2 {SET}{marks}%_{west} Gl\n{none}{green}%_6 {SET}%_GT\n")
        };
        let outline = |overprint: u8| format!("%_0 G\n%_{overprint} R\n%_0.25 w 0 J 0 j 10 M [] 0 d\n");
        let band = |fill: &str, overprint: u8| format!("{fill}{}%_1 1 1 0 0 Gf\n%_1 Gp\n%_2 {SET}", outline(overprint));
        let (east, west) = (band(fill, 1), band("%_0 1 0 Xa\n%_0 O\n", 0));
        let bands = format!("%_0 Gl\n{east}{marks}%_1 Gl\n{west}{green}%_6 {SET}%_GT\n");
        let mut checked = vec![];
        for (what, doc) in painted_kinds() {
            let want = match what {
                "line" => &lines(1),
                "scatter" => &lines(2),
                "filled lines" => &bands,
                _ => &all,
            };
            assert_eq!(&customizations(what, &doc), want, "{what}");
            checked.push(what);
        }
        assert_eq!(checked, ["column", "stacked column", "area", "pie", "line", "filled lines", "scatter"]);
    }

    /// A graph whose series keep no paint, or the one the graph draws them in by default, has no more records than
    /// without this, and so has one drawn with graph designs.
    #[test]
    fn a_series_in_the_default_paint_has_no_customization() {
        let mut graphs: Vec<(&str, Document)> = kept();
        for (what, kind, width) in
            [("columns", GraphKind::Column, 0.0), ("stacked columns", GraphKind::StackedColumn, 0.25), ("wedges", GraphKind::Pie, 0.5)]
        {
            let stroke = if width > 0.0 { Paint::solid(Color::WHITE) } else { Paint::None };
            let default = |s: usize| SeriesPaint {
                fill: Some(Paint::solid(default_series_color(s, ColorMode::Rgb))),
                stroke: Some(stroke.clone()),
                stroke_width: (width > 0.0).then_some(width),
                ..SeriesPaint::default()
            };
            graphs.push((what, painted_in_records(spec(kind), vec![default(0), default(1)])));
        }
        let (_, mut designed) = kept().into_iter().find(|(what, _)| *what == "vertically scaled columns").expect("a graph with designs");
        edit_graphs(&mut designed, &|g| g.series_paints = by_hand());
        graphs.push(("columns drawn with a design", designed));
        for (what, doc) in &graphs {
            let [before, after] = heads(doc).unwrap_or_else(|| panic!("{what}: records"));
            assert_eq!(after, before, "{what}");
        }
    }

    /// Paint that does not fit sets a warning flag. The customizations keep paint that fits in the same or another series.
    #[test]
    fn a_series_that_keeps_a_gradient_has_no_customization() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
        let long = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("a".repeat(MAX_SWATCH_NAME + 1)), tint: 1.0 };
        let dashed = |pattern, align_corners| {
            let mut paint = by_hand().remove(0);
            paint.stroke_style.as_mut().expect("a stroke style").dash = Some(Dash { pattern, offset: 0.0, align_corners });
            paint
        };
        for (what, paint, left_out) in [
            ("a gradient fill", SeriesPaint { fill: Some(gradient.clone()), ..by_hand().remove(0) }, true),
            ("a gradient stroke", SeriesPaint { stroke: Some(gradient), ..by_hand().remove(0) }, true),
            ("a pattern fill", SeriesPaint { fill: Some(pattern), ..by_hand().remove(0) }, true),
            ("a long swatch name", SeriesPaint { fill: Some(long), ..by_hand().remove(0) }, true),
            ("seven different dash lengths", dashed((1..=7).map(f64::from).collect(), false), true),
            ("dashes fitted to corners", dashed(vec![6.0, 3.0], true), true),
            ("a held paint", by_hand().remove(0), false),
        ] {
            let doc = painted_in_records(spec(GraphKind::Column), vec![paint, by_hand().remove(1)]);
            let art = &doc.layers[0].children().expect("a layer")[0];
            let r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(&doc), None).expect("graph records");
            assert_eq!(r.paint_left_out, left_out, "{what}");
            let green = "%_1 Gl\n%_0 1 0 Xa\n%_0 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n%_2 0 Gx\n%_GX\n%_GT\n";
            let styles = customizations(what, &doc);
            if left_out {
                assert_eq!(styles, green, "{what}");
            } else {
                assert!(styles.starts_with("%_0 Gl\n") && styles.ends_with(green), "{what}");
            }
        }
        let mut g = spec(GraphKind::Line);
        g.filled_lines = true;
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        for (fill, stroke_style, left_out, band) in [
            (Some(red), None, true, "%_1 0 0 Xa\n"),
            (None, None, false, "%_0 0 1 Xa\n"),
            (None, by_hand().remove(0).stroke_style, true, "%_0 0 1 Xa\n"),
        ] {
            let paint = SeriesPaint { fill, stroke: Some(blue.clone()), stroke_style, ..SeriesPaint::default() };
            let doc = painted_in_records(g.clone(), vec![paint, by_hand().remove(1)]);
            let art = &doc.layers[0].children().expect("a layer")[0];
            let r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(&doc), None).expect("graph records");
            assert_eq!(r.paint_left_out, left_out);
            let styles = customizations("filled lines with a widthless stroke", &doc);
            assert!(styles.starts_with(&format!("%_0 Gl\n{band}")));
            assert!(styles.ends_with("%_0 1 0 Xa\n%_0 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n%_6 0 Gx\n%_GX\n%_GT\n"));
        }
    }

    /// A pattern the file defines is a series' paint style, 2 in `Gf`, on its fill and on its stroke. Another one, and
    /// any in the form without patterns, is left out.
    #[test]
    fn a_pattern_the_file_defines_is_a_series_paint_style() {
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: craft_geom::Affine::IDENTITY };
        let paint = SeriesPaint { fill: Some(pattern("Dots")), stroke: Some(pattern("Dots")), stroke_width: Some(2.0), ..SeriesPaint::default() };
        let doc = painted_in_records(spec(GraphKind::Column), vec![paint]);
        let art = &doc.layers[0].children().expect("a layer")[0];
        let with = |patterns: Vec<Paint>| EditingForm { patterns, ..EditingForm::default() };
        for (form, written) in [(Some(with(vec![pattern("Dots")])), true), (Some(with(vec![pattern("Lines")])), false), (None, false)] {
            let mut r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(&doc), form.as_ref()).expect("graph records");
            assert_eq!(r.paint_left_out, !written, "{form:?}");
            r.paint_series(|p, stroke| {
                assert_eq!(p, &pattern("Dots"));
                format!("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] {}\n", if stroke { 'P' } else { 'p' })
            });
            let style = "%_(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n%_0 O\n%_(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P\n%_0 R\n";
            assert_eq!((r.head.contains(style), r.head.contains("%_1 1 2 2 0 Gf\n")), (written, written), "{form:?}: {}", r.head);
        }
    }

    #[test]
    fn a_widthless_column_stroke_is_left_out_with_or_without_a_custom_fill() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let custom_fill = "%_1 0 0 Xa\n%_0 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n%_2 0 Gx\n%_GX\n%_GT\n";
        for (fill, expected) in [(None, None), (Some(red), Some(custom_fill))] {
            let paint = SeriesPaint { fill, stroke: Some(blue.clone()), ..SeriesPaint::default() };
            let doc = painted_in_records(spec(GraphKind::Column), vec![paint]);
            let art = &doc.layers[0].children().expect("a layer")[0];
            let mut r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(&doc), None).expect("graph records");
            assert!(r.paint_left_out, "expected customization: {expected:?}");
            r.paint_series(ops);
            assert_eq!(r.head.split_once("%_0 Gl\n").map(|(_, style)| style), expected);
        }
    }

    #[test]
    fn a_series_line_with_default_width_warns_when_its_dashes_do_not_fit() {
        let mut paint = by_hand().remove(0);
        paint.stroke_width = None;
        paint.stroke_style.as_mut().expect("a stroke style").dash =
            Some(Dash { pattern: (1..=7).map(f64::from).collect(), offset: 0.0, align_corners: false });
        let doc = painted_in_records(spec(GraphKind::Line), vec![paint, by_hand().remove(1)]);
        let art = &doc.layers[0].children().expect("a layer")[0];
        let mut r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(&doc), None).expect("graph records");
        assert!(r.paint_left_out);
        r.paint_series(ops);
        assert!(!r.head.contains("%_0 Gl\n"));
    }

    /// The most series a graph may have, all painted by hand, each have their customization, fewer than the reader
    /// applies. A graph with one more series has no records.
    #[test]
    fn the_most_series_have_their_customizations_and_one_more_has_no_records() {
        let painted = |count: usize| {
            let mut g = spec(GraphKind::Column);
            (g.series, g.categories) = (vec![], vec![]);
            g.set_cells(vec![vec![Some(5.0); count]]);
            painted_in_records(g, vec![by_hand().remove(1); count])
        };
        let most = customizations("256 series", &painted(MAX_GRAPH_SERIES));
        assert_eq!((most.matches("%_GX\n").count(), most.contains("%_255 Gl\n")), (256, true));
        assert!(heads(&painted(MAX_GRAPH_SERIES + 1)).is_none());
    }
}
