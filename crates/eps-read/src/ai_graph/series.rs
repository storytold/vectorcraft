//! The fill and stroke a live graph keeps for a series, as its records give them (version 7 specification,
//! appendix A.3): a customization names the series (`Gl`) and the part of it (`Gx`: 2 all of it with its
//! legend, 6 its marks and its legend's mark), and says that it sets a paint style (`1 Gp`), which the paint
//! operators and `Gf` give. A series in the paint the graph draws it in by default has none. A paint style is black or
//! white, a process or custom color or a pattern (`Gf`'s styles 0 to 3), or in the Windows version 4.0 alone a blend (4),
//! so a gradient is left out of it, and the style has the graph's default paint in its place.

use std::fmt::Write;
use std::sync::Arc;

use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{
    ColorMode, Document, FILLED_LINE_OUTLINE_WIDTH, GraphKind, GraphSpec, MAX_GRAPH_SERIES, Node, SERIES_LINE_WIDTH, SeriesPaint, StrokeLayer,
    default_gray, default_series_color,
};

use super::designs::{copies_show_design, draws_design};
use super::{BandForm, Records, columns_per_series, default_fill, draws_lines, ink_style};
use crate::ai_ops::{dash_fits, line_style};

/// Most customizations one graph applies.
pub(crate) const MAX_CUSTOMIZATIONS: usize = 4096;

/// Each series has at most a graph style, a column design, a mark design and two paint styles, and the axis lines and
/// labels of a graph have fewer than 64 customizations.
const _: () = assert!(5 * MAX_GRAPH_SERIES + 64 <= MAX_CUSTOMIZATIONS);

/// Longest name in bytes of a swatch that a series' customization uses. A paint with a longer one is left out.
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

/// The series paint customizations of graph `g`, drawn as `children` in `doc`, and whether they leave out any series paint.
/// A series drawn by default needs no paint customization. One drawn with a graph design has the paint it is drawn in
/// without the design, unless its copies aren't in the design's own paint ([`copies_show_design`]): the reader keeps a
/// graph with such copies and a painted series as its art. `patterns` are the pattern paints the file defines.
pub(super) fn looks(g: &GraphSpec, children: &[Arc<Node>], series: usize, doc: &Document, patterns: &[Paint]) -> (Vec<SeriesLook>, bool) {
    let mut left_out = false;
    let mut looks = vec![];
    let cells = if g.filled_lines { g.cells() } else { vec![] };
    for s in 0..series {
        if draws_design(g, s)
            && let Some(slot) = g.series_paints.get(s)
        {
            left_out |= [slot.fill_opacity, slot.stroke_opacity, slot.opacity, slot.group_opacity].into_iter().flatten().any(|o| o != 1.0)
                || [slot.fill_blend, slot.stroke_blend, slot.blend, slot.group_blend].into_iter().flatten().any(|b| b != BlendMode::Normal)
                || slot.group_isolate
                || slot.group_knockout.unwrap_or_default() != vectorcraft_doc::Knockout::Neutral
                || slot.group_knockout_shape
                || slot.fill_unit_box
                || slot.stroke_unit_box
                || slot.no_outline
                || slot.no_line;
        }
        let thin_line = BandForm::of(g, &cells, s).is_some_and(|bands| bands.thin_line);
        let Some(look) = series_look(g, (s, thin_line), doc.color_mode, patterns, &mut left_out) else { continue };
        if copies_show_design(doc, children, g, s) {
            looks.push(look);
        } else {
            left_out = true;
        }
    }
    (looks, left_out)
}

/// Can a paint style give `p`, with the file's `patterns`?
fn has_paint_style(p: &Paint, patterns: &[Paint]) -> bool {
    match p {
        Paint::None => true,
        Paint::Solid { swatch, .. } => swatch.as_ref().is_none_or(|name| name.len() <= MAX_SWATCH_NAME),
        Paint::Pattern { .. } => patterns.contains(p),
        Paint::Gradient(_) => false,
    }
}

/// The paint `kept` for a series of type `kind` (`filled_lines`: drawn as bands) as its records give it, and whether they
/// leave out some of it. A fill or stroke that a paint style can't give is as if the graph kept none: a gradient, a
/// pattern that isn't one of `patterns`, a swatch with a name past [`MAX_SWATCH_NAME`], and a stroke with dashes the
/// format can't list.
fn written_slot(kept: &SeriesPaint, (kind, filled_lines): (GraphKind, bool), patterns: &[Paint]) -> (SeriesPaint, bool) {
    let held = |p: &Paint| has_paint_style(p, patterns);
    let default_width = if draws_lines(kind) && !filled_lines { SERIES_LINE_WIDTH } else { kind.default_mark_stroke_width() };
    let width = kept.stroke_width.unwrap_or(default_width);
    let drawn_dashes_fit = |p: &Paint| {
        let mut st = StrokeLayer::new(p.clone(), width);
        if let Some(style) = &kept.stroke_style {
            style.apply(&mut st);
        }
        let drawn = !p.is_none() && width > 0.0 && width.is_finite();
        !drawn || (dash_fits(&st) && st.dash.as_ref().is_none_or(|d| !d.align_corners))
    };
    let fill = kept.fill.as_ref().is_none_or(held);
    let stroke = kept.stroke.as_ref().is_none_or(|p| held(p) && drawn_dashes_fit(p));
    let mut slot = kept.clone();
    if !fill {
        (slot.fill, slot.fill_overprint) = (None, false);
    }
    if !stroke {
        (slot.stroke, slot.stroke_width, slot.stroke_overprint, slot.stroke_style) = (None, None, false, None);
    }
    (slot, !(fill && stroke))
}

/// Whether the records of a series drawn without bands leave out what `slot` keeps for them alone: a fill that they
/// wouldn't take from the stroke, else from the series' default color (`default` tells it), or an overprint of their
/// outline other than the stroke's.
fn bands_left_out(slot: &SeriesPaint, default: impl Fn(&Paint) -> bool) -> bool {
    let stroke = slot.stroke.as_ref().filter(|p| !p.is_none());
    let overprint = slot.band_overprint.is_some_and(|on| on != slot.stroke_overprint);
    let follows = |band: &Paint| stroke.map_or_else(|| default(band), |stroke| stroke == band);
    overprint || (slot.fill.is_none() && slot.band_fill.as_ref().is_some_and(|band| !follows(band)))
}

/// Whether the stroke `slot` keeps for the line of a series with bands opens in other paint, when they are filled with
/// `band` and its marks have no stroke: it takes the paint of the bands then. A series without a stroke opens so again
/// beside bands without a fill or in the series' default color (`default` tells it).
fn band_replaces_stroke(slot: &SeriesPaint, band: &Paint, default: impl Fn(&Paint) -> bool) -> bool {
    match slot.stroke.as_ref().filter(|p| !p.is_none()) {
        Some(stroke) => stroke != band,
        None => !band.is_none() && !default(band),
    }
}

/// Checks whether the kept stroke has paint and an explicit width that prevents it from drawing.
fn painted_stroke_without_width(slot: &SeriesPaint) -> bool {
    slot.stroke.as_ref().is_some_and(|p| !p.is_none()) && slot.stroke_width.is_some_and(|w| !(w > 0.0 && w.is_finite()))
}

/// What the records give for series `s` of `g`, its paint as a paint style can give it ([`written_slot`]). `left_out` is set
/// when they leave out some of it. `None` for a series they give no paint. `thin_line` tells whether the series has a
/// thin line beside its bands ([`BandForm::thin_line`]), whose stroke the art shows.
fn series_look(g: &GraphSpec, (s, thin_line): (usize, bool), mode: ColorMode, patterns: &[Paint], left_out: &mut bool) -> Option<SeriesLook> {
    let slot = g.series_paints.get(s)?;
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
    // Bands and marks look alike with an empty stroke and with none, and only a thin line shows which the series keeps.
    *left_out |= filled_lines && !thin_line && slot.stroke.as_ref().is_some_and(Paint::is_none);
    let hidden_line = thin_line && filled_lines && painted_stroke_without_width(slot);
    *left_out |= hidden_line;
    let thin_line = thin_line && !hidden_line;
    let cmyk = (mode == ColorMode::Cmyk).then_some(0.0);
    *left_out |= !filled_lines && bands_left_out(slot, |p| default_series_fill(s, p, cmyk));
    let keeps_fill = slot.fill.is_some();
    // The fill the series keeps for its bands alone.
    let band_fill = slot.band_fill.as_ref().filter(|_| filled_lines && !keeps_fill);
    let (slot, partly) = &written_slot(slot, (kind, filled_lines), patterns);
    *left_out |= *partly;
    let default_outline = !filled_lines || slot.band_overprint.is_none_or(|on| on == slot.stroke_overprint);
    let default_bands = default_outline && band_fill.is_none_or(|p| default_series_fill(s, p, cmyk));
    (!(default_bands && default_look(s, slot, (kind, filled_lines), cmyk))).then_some(())?;
    if band_fill.is_some_and(|p| !has_paint_style(p, patterns)) {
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
    // Beside marks without a stroke the overprint of the bands' outline is read as the series' own, unless a thin line
    // with paint shows that one.
    let painted_line = thin_line && slot.stroke.as_ref().is_none_or(|p| !p.is_none());
    *left_out |= !default_outline && mark.is_none() && !painted_line;
    let replaced = |band: &Paint| band_replaces_stroke(slot, band, |p| default_series_fill(s, p, cmyk));
    *left_out |= mark.is_none() && !thin_line && band_fill.is_some_and(replaced);
    let series_line = (lines && !filled_lines && (slot.stroke.is_some() || slot.stroke_overprint))
        .then(|| Look { fill: None, stroke: stroke(default(), SERIES_LINE_WIDTH) });
    let column = s * columns_per_series(g.kind);
    if !lines {
        return Some(SeriesLook { column, whole: Some(Look { fill, stroke: mark }), marks: None });
    }
    let whole = if filled_lines {
        // A band has the series' fill, else the one kept for the bands, else the color of the series' stroke when the
        // series keeps no fill, and a thin black outline.
        let kept = slot.fill.as_ref().or(band_fill).or_else(|| slot.stroke.as_ref().filter(|p| !keeps_fill && !p.is_none()));
        let band = kept.cloned().unwrap_or_else(default);
        let outline = StrokeLayer {
            overprint: slot.band_overprint.unwrap_or(slot.stroke_overprint),
            ..StrokeLayer::new(Paint::solid(default_gray(0.0, 1.0, mode)), FILLED_LINE_OUTLINE_WIDTH)
        };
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
    pub fn paint_series(&mut self, mut color: impl FnMut(&Paint, bool) -> String) {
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
    use super::super::sample::{by_hand, edit_graphs, inked, kept, painted_in_records, painted_kinds, spec};
    use super::super::{Designs, EditingForm, records};
    use super::*;
    use vectorcraft_color::GradientPaint;
    use vectorcraft_color::gradient::Gradient;
    use vectorcraft_doc::{Appearance, Dash, PatternDef};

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
    /// without this.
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
        for (what, doc) in &graphs {
            let [before, after] = heads(doc).unwrap_or_else(|| panic!("{what}: records"));
            assert_eq!(after, before, "{what}");
        }
    }

    /// The records of the graph in `doc` in the version 7 form.
    fn made(doc: &Document) -> Records {
        let art = &doc.layers[0].children().expect("a layer")[0];
        records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(doc), None).expect("graph records")
    }

    /// A series drawn with a graph design has the customization of the same series without the design, after the design's
    /// own. A series whose copies aren't in the design's own paint has none, and its paint is left out.
    #[test]
    fn a_series_drawn_with_a_design_has_the_customization_of_its_paint() {
        let (_, mut doc) = kept().into_iter().find(|(what, _)| *what == "vertically scaled columns").expect("a graph with designs");
        edit_graphs(&mut doc, &|g| g.series_paints = by_hand());
        let plain = customizations("columns", &painted_in_records(spec(GraphKind::Column), by_hand()));
        let designed = customizations("columns drawn with a design", &doc);
        let (designs, paints) = designed.split_at(designed.len() - plain.len());
        assert_eq!((designs.matches("GD\n").count(), designs.contains("Gp"), paints), (2, false, plain.as_str()));
        assert!(!made(&doc).paint_left_out);
        let art = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 20.0));
        let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        doc.graph_designs[0].art = Arc::new(Node::path(doc.alloc_id(), art, blue));
        assert!(made(&doc).paint_left_out);
        assert!(!customizations("columns drawn as red copies of a blue design", &doc).contains("Gp"));
    }

    /// A line graph with gradient markers has customizations for its lines, which the graph doesn't draw, and for its
    /// markers, in the graph's default color in place of the gradient.
    #[test]
    fn a_hidden_line_is_kept_beside_a_gradient_fill() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let paint = SeriesPaint { fill: Some(gradient), stroke: Some(blue), ..SeriesPaint::default() };
        let mut g = spec(GraphKind::Line);
        g.connect_points = false;
        let doc = painted_in_records(g, vec![paint]);
        assert!(made(&doc).paint_left_out);
        let line = "%_0 Gl\n%_0 0 1 XA\n%_0 R\n%_1 w 0 J 0 j 10 M [] 0 d\n%_0 1 0 1 0 Gf\n%_1 Gp\n%_2 0 Gx\n%_GX\n";
        let markers = format!("%_{}%_0 O\n%_1 0 0 0 0 Gf\n%_1 Gp\n%_6 0 Gx\n%_GX\n%_GT\n", default_fill_ops());
        assert_eq!(customizations("a line graph", &doc), format!("{line}{markers}"));
    }

    /// The outline of the bands of a line graph with filled lines has the overprint kept for it, and the stroke of the
    /// markers keeps the series' own. A series in its default paint has customizations for that overprint too, but no
    /// stroke that keeps its own, which is noted as left out.
    #[test]
    fn the_outline_of_bands_is_written_with_the_overprint_kept_for_it() {
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let plain = SeriesPaint { band_overprint: Some(true), ..SeriesPaint::default() };
        let stroked = |stroke_overprint: bool| SeriesPaint {
            stroke: Some(blue.clone()),
            stroke_width: Some(2.0),
            stroke_overprint,
            band_overprint: Some(!stroke_overprint),
            ..SeriesPaint::default()
        };
        for (what, paint, outline, markers) in [
            ("default paint", plain, "%_1 R\n%_0.25 w", None),
            ("the bands", stroked(false), "%_1 R\n%_0.25 w", Some("%_0 R\n%_2 w")),
            ("the markers", stroked(true), "%_0 R\n%_0.25 w", Some("%_1 R\n%_2 w")),
        ] {
            let mut g = spec(GraphKind::Line);
            g.filled_lines = true;
            let doc = painted_in_records(g, vec![paint]);
            let text = customizations(what, &doc);
            let (bands, marks) = text.split_once("%_GX\n").expect("a customization of the bands");
            assert!(bands.contains(outline), "{what}: {bands}");
            assert_eq!(markers.is_some_and(|stroke| marks.contains(stroke)), markers.is_some(), "{what}: {marks}");
            assert_eq!(made(&doc).paint_left_out, markers.is_none(), "{what}");
        }
    }

    /// The operators of the fill the first series has by default.
    fn default_fill_ops() -> String {
        ops(&Paint::solid(default_series_color(0, ColorMode::Rgb)), false)
    }

    /// Paint that does not fit sets a warning flag and has the graph's default paint in its place. The customizations keep
    /// paint that fits in the same or another series.
    #[test]
    fn a_paint_that_does_not_fit_leaves_the_others_of_its_series() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
        let long = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("a".repeat(MAX_SWATCH_NAME + 1)), tint: 1.0 };
        let dashed = |pattern, align_corners| {
            let mut paint = by_hand().remove(0);
            paint.stroke_style.as_mut().expect("a stroke style").dash = Some(Dash { pattern, offset: 0.0, align_corners });
            paint
        };
        let line = "%_0 0 1 XA\n%_1 R\n%_3 w 1 J 2 j 4 M [6 3] 1 d\n";
        let line_alone: &str = &format!("%_{}%_0 O\n{line}%_1 1 0 1 0 Gf\n", default_fill_ops());
        let fill_alone = "%_1 0 0 Xa\n%_1 O\n%_1 0 1 0 0 Gf\n";
        let both: &str = &format!("%_1 0 0 Xa\n%_1 O\n{line}%_1 1 1 1 0 Gf\n");
        for (what, paint, left_out, own) in [
            ("a gradient fill", SeriesPaint { fill: Some(gradient.clone()), ..by_hand().remove(0) }, true, line_alone),
            ("a gradient stroke", SeriesPaint { stroke: Some(gradient.clone()), ..by_hand().remove(0) }, true, fill_alone),
            ("a pattern fill", SeriesPaint { fill: Some(pattern), ..by_hand().remove(0) }, true, line_alone),
            ("a long swatch name", SeriesPaint { fill: Some(long), ..by_hand().remove(0) }, true, line_alone),
            ("seven different dash lengths", dashed((1..=7).map(f64::from).collect(), false), true, fill_alone),
            ("dashes fitted to corners", dashed(vec![6.0, 3.0], true), true, fill_alone),
            ("a held paint", by_hand().remove(0), false, both),
        ] {
            let doc = painted_in_records(spec(GraphKind::Column), vec![paint, by_hand().remove(1)]);
            assert_eq!(made(&doc).paint_left_out, left_out, "{what}");
            let green = "%_1 Gl\n%_0 1 0 Xa\n%_0 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n%_2 0 Gx\n%_GX\n%_GT\n";
            assert_eq!(customizations(what, &doc), format!("%_0 Gl\n{own}%_1 Gp\n%_2 0 Gx\n%_GX\n{green}"), "{what}");
        }
        let mut g = spec(GraphKind::Line);
        g.filled_lines = true;
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let default_band = &format!("%_{}", default_fill_ops());
        for (fill, stroke_style, left_out, band) in [
            (Some(gradient), None, true, default_band.as_str()),
            (Some(red), None, true, "%_1 0 0 Xa\n"),
            (None, None, false, "%_0 0 1 Xa\n"),
            (None, by_hand().remove(0).stroke_style, true, "%_0 0 1 Xa\n"),
        ] {
            let paint = SeriesPaint { fill, stroke: Some(blue.clone()), stroke_style, ..SeriesPaint::default() };
            // An empty stroke is left out of the records too, so the second series has none.
            let second = SeriesPaint { stroke: None, ..by_hand().remove(1) };
            let doc = painted_in_records(g.clone(), vec![paint, second]);
            assert_eq!(made(&doc).paint_left_out, left_out);
            let styles = customizations("filled lines with a widthless stroke", &doc);
            assert!(styles.starts_with(&format!("%_0 Gl\n{band}")));
            assert!(styles.ends_with("%_0 1 0 Xa\n%_0 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n%_6 0 Gx\n%_GX\n%_GT\n"));
        }
    }

    /// A pattern a series is drawn in and the file defines is a paint style, 2 in `Gf`, on the fill and on the stroke. A
    /// graph drawn in another pattern has no records, and a pattern the art doesn't show is left out. The version 7 form
    /// defines a pattern of plain art within its tile.
    #[test]
    fn a_pattern_the_file_defines_is_a_series_paint_style() {
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
        let with = |patterns: Vec<Paint>| Some(EditingForm { patterns, ..EditingForm::default() });
        for stroke in [false, true] {
            let mut doc = inked(GraphKind::Column, &pattern, stroke);
            let head = |doc: &Document, form: Option<EditingForm>| {
                let art = &doc.layers[0].children().expect("a layer")[0];
                let mut r = records(art, craft_geom::Affine::IDENTITY, false, &mut Designs::new(doc), form.as_ref())?;
                assert_eq!((r.paint_left_out, &r.patterns), (false, &vec![pattern.clone()]), "{form:?}");
                r.paint_series(|p, stroke| {
                    let op = if stroke { 'P' } else { 'p' };
                    if *p == pattern { format!("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] {op}\n") } else { ops(p, stroke) }
                });
                Some(r.head)
            };
            let style = if stroke { "%_1 1 0 2 0 Gf\n" } else { "%_1 0 2 0 0 Gf\n" };
            let shows = |head: Option<String>| head.map(|head| head.contains("%_(Dots) 0 0 1 1 ") && head.contains(style));
            assert_eq!(shows(head(&doc, with(vec![pattern.clone()]))), Some(true), "stroke: {stroke}");
            assert_eq!(head(&doc, with(vec![])), None, "stroke: {stroke}");
            assert_eq!(head(&doc, None), None, "stroke: {stroke}, no such pattern");
            let dot = craft_geom::shapes::ellipse(craft_geom::Rect::new(2.0, 2.0, 8.0, 8.0));
            let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            let dot = Arc::new(Node::path(doc.alloc_id(), dot, red));
            let mut def = PatternDef::new("Dots", vec![dot]);
            def.tile = craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0);
            doc.patterns = vec![def];
            assert_eq!(shows(head(&doc, None)), Some(true), "stroke: {stroke}");
            doc.patterns[0].tile = craft_geom::Rect::new(0.0, 0.0, 5.0, 5.0);
            assert_eq!(head(&doc, None), None, "stroke: {stroke}, art past the tile");
        }
        let hidden = SeriesPaint { fill: Some(pattern), ..SeriesPaint::default() };
        assert!(made(&painted_in_records(spec(GraphKind::Column), vec![hidden])).paint_left_out);
    }

    /// A band is written with the fill kept for the bands alone, not with the stroke of the markers. A band fill that does
    /// not fit is left out, and one kept beside no other paint is written. Beside marks without a stroke the bands' fill
    /// is read as the paint of the series' stroke, so another paint the series has for its line is noted as left out.
    #[test]
    fn bands_are_written_with_the_fill_kept_for_them() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let gray = Paint::solid(default_series_color(0, ColorMode::Rgb));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        for (what, band_fill, (stroke, stroke_width), band, noted) in [
            ("a default band beside a red stroke", &gray, (Some(&red), Some(3.0)), Some(ops(&gray, false)), false),
            ("a blue band beside a red stroke", &blue, (Some(&red), Some(3.0)), Some(ops(&blue, false)), false),
            ("a blue band beside a red line", &blue, (Some(&red), None), Some(ops(&blue, false)), true),
            ("a default band beside a red line", &gray, (Some(&red), None), Some(ops(&gray, false)), true),
            ("an unfilled band beside a red line", &Paint::None, (Some(&red), None), None, true),
            ("a red band beside a red line", &red, (Some(&red), None), Some(ops(&red, false)), false),
            ("a blue band alone", &blue, (None, None), Some(ops(&blue, false)), true),
            ("an unfilled band alone", &Paint::None, (None, None), None, false),
            ("an unfilled band beside a line without paint", &Paint::None, (Some(&Paint::None), None), None, true),
            ("a default band beside a line without paint", &gray, (Some(&Paint::None), None), None, true),
            ("a gradient band", &gradient, (Some(&red), Some(3.0)), None, true),
        ] {
            let paint = SeriesPaint { band_fill: Some(band_fill.clone()), stroke: stroke.cloned(), stroke_width, ..SeriesPaint::default() };
            let g = GraphSpec { filled_lines: true, series_paints: vec![paint], ..spec(GraphKind::Line) };
            let mut doc = Document::new(100.0, 100.0);
            doc.color_mode = ColorMode::Rgb;
            let (looks, left_out) = looks(&g, &[], 1, &doc, &[]);
            assert_eq!(left_out, noted, "{what}");
            let written = looks.first().and_then(|look| look.whole.as_ref()?.fill.as_ref()).map(|(paint, _)| ops(paint, false));
            assert_eq!(written, band, "{what}");
        }
        // Points in one place give a thin line, which shows the stroke beside the band of the other points.
        let in_place = vec![Some(5.0), Some(5.0)];
        for (what, cells, noted) in [
            ("a thin line", vec![in_place.clone(), in_place.clone(), vec![None; 2], in_place.clone(), vec![Some(7.0), Some(8.0)]], false),
            ("a thin line alone", vec![in_place.clone(); 2], false),
            ("bands alone", vec![in_place, vec![Some(7.0), Some(8.0)]], true),
        ] {
            for (stroke, band_overprint) in
                [(Some(&red), None), (Some(&Paint::None), None), (None, None), (Some(&red), Some(true)), (None, Some(true))]
            {
                let paint = SeriesPaint { band_fill: Some(blue.clone()), stroke: stroke.cloned(), band_overprint, ..SeriesPaint::default() };
                let mut g = GraphSpec { filled_lines: true, series_paints: vec![paint], ..spec(GraphKind::Scatter) };
                g.set_cells(cells.clone());
                let (looks, left_out) = looks(&g, &[], 1, &Document::new(100.0, 100.0), &[]);
                let band = looks.first().and_then(|look| look.whole.as_ref()?.fill.as_ref()).map(|(paint, _)| paint);
                assert_eq!((left_out, band), (noted, Some(&blue)), "{what}: {stroke:?}, {band_overprint:?}");
            }
            if !noted {
                for band_fill in [&blue, &red] {
                    for band_overprint in [None, Some(true)] {
                        let paint = SeriesPaint {
                            band_fill: Some(band_fill.clone()),
                            stroke: Some(red.clone()),
                            stroke_width: Some(0.0),
                            band_overprint,
                            ..SeriesPaint::default()
                        };
                        let mut g = GraphSpec { filled_lines: true, series_paints: vec![paint], ..spec(GraphKind::Scatter) };
                        g.set_cells(cells.clone());
                        let (_, left_out) = looks(&g, &[], 1, &Document::new(100.0, 100.0), &[]);
                        assert!(left_out, "{what}: zero-width red stroke, {band_fill:?}, {band_overprint:?}");
                    }
                }
            }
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
        assert!(made(&doc).paint_left_out);
        let markers = "%_0 Gl\n%_1 0 0 Xa\n%_1 O\n%_1 0 1 0 0 Gf\n%_1 Gp\n%_6 0 Gx\n%_GX\n%_1 Gl\n";
        assert!(customizations("a line graph", &doc).starts_with(markers));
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
