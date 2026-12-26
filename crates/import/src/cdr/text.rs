//! A drawing's text as type: artistic text as point type and paragraph text as area type in its
//! frame, each paragraph with its alignment and each run with its font, size, weight, slant, fill
//! and outline.

use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model as cd;
use kurbo::{Affine, Point, Rect};
use vectorcraft_color::Paint;
use vectorcraft_doc::{CharStyle, Justify, Node, NodeKind, ParaStyle, StrokeAlign, TextKind, TextObject, TextRun};

use super::shapes::{Builder, affine, blend};

/// A line break inside a paragraph, as type stores it.
const LINE_BREAK: char = '\u{2028}';

impl Builder {
    /// Text `t` placed by `to_doc`, as a type object; `None` when it holds no characters, or when
    /// its matrix places it nowhere or places its origin past the document's range, or, for text
    /// that opens as point type, places the estimate of its extent that [`in_range_as_point`]
    /// makes past that range; the last two count it in `text_left_out` with the limits warning. A
    /// frame of no area, of sizes that are not numbers or past the document's range opens as point
    /// type and sets `text_repaired`.
    pub(super) fn text(&mut self, t: &cd::Text, to_doc: Affine) -> Option<Arc<Node>> {
        // Text space has y pointing down; the drawing's has y pointing up.
        let xf = to_doc * affine(&t.matrix) * Affine::FLIP_Y;
        let det = xf.determinant();
        let origin = xf * Point::ZERO;
        let placed = xf.as_coeffs().iter().all(|v| v.is_finite()) && det.is_finite() && det.abs() > 1e-12 && in_range(origin);
        if !placed {
            self.text_left_out += 1;
            self.note(Warning::TooDeep);
            return None;
        }
        // A run's outline width and dashes are in the drawing's points; the type's are in its own
        // space, which the text's matrix scales.
        let scale = cd_scale(&t.matrix);
        let mut repaired = false;
        let mut strokes_approximated = false;
        let mut runs: Vec<TextRun> = Vec::new();
        let mut paras = Vec::with_capacity(t.paragraphs.len());
        for (i, p) in t.paragraphs.iter().enumerate() {
            if i > 0 {
                match runs.last_mut() {
                    Some(last) => last.text.push('\n'),
                    None => runs.push(TextRun::new("\n", CharStyle::default())),
                }
            }
            for r in &p.runs {
                let text = r.text.replace('\n', &LINE_BREAK.to_string());
                if text.is_empty() {
                    continue;
                }
                let (style, repair, approximate) = self.char_style(r, &t.matrix, scale);
                repaired |= repair;
                strokes_approximated |= approximate;
                match runs.last_mut() {
                    Some(last) if last.style == style => last.text.push_str(&text),
                    _ => runs.push(TextRun::new(text, style)),
                }
            }
            paras.push(ParaStyle { justify: justify(p.align), ..ParaStyle::default() });
        }
        if runs.iter().all(|r| r.text.chars().all(|c| c == '\n')) {
            return None;
        }
        // Area type wraps inside its frame, so only the frame's corners are checked.
        let area = t.frame.map(|(w, h)| {
            let frame = Rect::from_points(Point::ZERO, Point::new(w, h));
            let corners = [frame.origin(), Point::new(frame.x1, frame.y0), Point::new(frame.x0, frame.y1), Point::new(frame.x1, frame.y1)];
            (w.is_finite() && h.is_finite() && frame.area() > 0.0 && corners.iter().all(|c| in_range(xf * *c))).then_some(frame)
        });
        if !matches!(area, Some(Some(_))) && !in_range_as_point(&runs, t.paragraphs.len(), xf) {
            self.text_left_out += 1;
            self.note(Warning::TooDeep);
            return None;
        }
        self.text_repaired |= repaired || matches!(area, Some(None));
        self.text_strokes_approximated |= strokes_approximated;
        let mut obj = TextObject::point(Point::ZERO, "", CharStyle::default());
        obj.runs = runs;
        obj.xf = xf;
        if let Some(Some(frame)) = area {
            obj.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(frame) };
        }
        obj.set_paragraph_styles(paras);
        obj.keep_type_values_in_range();
        let mut n = Node::new(self.doc.alloc_id(), NodeKind::Text(Box::new(obj)));
        n.opacity = if t.opacity.is_finite() { t.opacity.clamp(0.0, 1.0) } else { 1.0 };
        n.blend = blend(t.blend);
        Some(Arc::new(n))
    }

    /// The character style of run `r` in text placed by `matrix`, whose mean scale is `scale`. A
    /// run that names no font takes the default type's font, and one that gives no size takes
    /// 12 pt, VectorCraft's own default size; a size of 0 or less, not finite or past
    /// `vectorcraft_doc::MAX_COORD` takes 12 pt too. The style, whether its size was repaired and
    /// whether its outline was approximated are returned for text that is kept.
    fn char_style(&mut self, r: &cd::Run, matrix: &cd::Matrix, scale: f64) -> (CharStyle, bool, bool) {
        let default = CharStyle::default();
        let size = r.size.filter(|s| s.is_finite() && *s > 0.0 && *s <= vectorcraft_doc::MAX_COORD);
        let repaired = r.size.is_some() && size.is_none();
        let mut strokes_approximated = false;
        let mut style = CharStyle {
            font_family: r.font.as_deref().filter(|f| !f.trim().is_empty()).map_or_else(|| default.font_family.clone(), str::to_string),
            font_style: style_name(r.weight, r.italic),
            size: size.unwrap_or(default.size),
            fill: r.fill.as_ref().map_or(Paint::None, |c| self.paint(c)),
            ..default
        };
        if let Some(o) = &r.outline {
            // The type's stroke is drawn in its own space, so a stretch or skew there makes an
            // outline of one width on the page thicker on some sides than on others.
            if !o.scale_with && !conformal(matrix) {
                strokes_approximated = true;
            }
            let l = self.stroke(o, matrix);
            style.stroke = l.paint;
            // `stroke` keeps the width on the page within its limit; the type's own space only
            // rescales it.
            style.stroke_width = l.width / scale;
            // An outline behind a fill shows only its outer half, as a stroke of half the width
            // outside the glyphs does.
            if o.behind_fill && style.fill != Paint::None {
                style.stroke_width /= 2.0;
                style.stroke_align = StrokeAlign::Outside;
            }
            style.stroke_cap = l.cap;
            style.stroke_join = l.join;
            style.stroke_dash = l.dash.map(|mut d| {
                for v in &mut d.pattern {
                    *v /= scale;
                }
                d
            });
            style.keep_stroke_in_range();
        }
        (style, repaired, strokes_approximated)
    }
}

/// The mean scale of `m`: the square root of its area factor, 1 when it has none.
fn cd_scale(m: &cd::Matrix) -> f64 {
    let [a, b, c, d, _, _] = m.0;
    let s = (a * d - b * c).abs().sqrt();
    if s.is_finite() && s > 1e-12 { s } else { 1.0 }
}

/// Whether point type of `runs` in `paragraphs` paragraphs, placed by `xf`, stays within the
/// document's range by an estimate of its extent in both directions for any alignment: every
/// character as wide as the largest size, on one line, and twice that size for each paragraph
/// and line break to cover automatic leading.
fn in_range_as_point(runs: &[TextRun], paragraphs: usize, xf: Affine) -> bool {
    let size = runs.iter().map(|r| r.style.size).fold(0.0_f64, f64::max);
    let characters = runs.iter().map(|r| r.text.chars().count()).sum::<usize>();
    let lines = paragraphs + runs.iter().flat_map(|r| r.text.chars()).filter(|c| *c == LINE_BREAK).count();
    let (width, height) = (size * characters as f64, 2.0 * size * lines as f64);
    let corners = [Point::new(-width, -height), Point::new(width, -height), Point::new(-width, height), Point::new(width, height)];
    corners.iter().all(|c| in_range(xf * *c))
}

/// Whether `m` keeps circles round: a uniform scale with a rotation, mirrored or not.
fn conformal(m: &cd::Matrix) -> bool {
    let [a, b, c, d, _, _] = m.0;
    let tol = 1e-9 * (a.abs() + b.abs() + c.abs() + d.abs()).max(1e-12);
    ((a - d).abs() <= tol && (b + c).abs() <= tol) || ((a + d).abs() <= tol && (b - c).abs() <= tol)
}

/// Whether `p` is finite and within `MAX_COORD` of the origin.
fn in_range(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() <= crate::MAX_COORD && p.y.abs() <= crate::MAX_COORD
}

/// The paragraph alignment of `a`: lines spread to both edges keep the last line at the left.
fn justify(a: cd::Align) -> Justify {
    match a {
        cd::Align::None | cd::Align::Left => Justify::Left,
        cd::Align::Center => Justify::Center,
        cd::Align::Right => Justify::Right,
        cd::Align::Justify => Justify::JustifyLeft,
        cd::Align::ForceJustify => Justify::JustifyAll,
    }
}

/// The font style name for weight `weight` (rounded to the nearest hundred) and slant `italic`.
fn style_name(weight: u16, italic: bool) -> String {
    const NAMES: [&str; 9] = ["Thin", "ExtraLight", "Light", "Regular", "Medium", "SemiBold", "Bold", "ExtraBold", "Black"];
    let name = NAMES.get((usize::from(weight.clamp(100, 900)) + 50) / 100 - 1).copied().unwrap_or("Regular");
    match (name, italic) {
        ("Regular", true) => "Italic".into(),
        (n, true) => format!("{n} Italic"),
        (n, false) => n.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::appearance::{LineCap, LineJoin};

    fn run(text: &str) -> cd::Run {
        cd::Run {
            text: text.into(),
            font: Some("Serif A".into()),
            size: Some(18.0),
            weight: 400,
            italic: false,
            fill: Some(cd::Color::Cmyk([0.0, 0.0, 0.0, 1.0])),
            outline: None,
        }
    }

    fn text(frame: Option<(f64, f64)>, matrix: cd::Matrix, paragraphs: Vec<cd::Paragraph>) -> cd::Text {
        cd::Text { frame, matrix, paragraphs, opacity: 1.0, blend: cd::Blend::Normal, flags: cd::Flags::default() }
    }

    fn para(align: cd::Align, runs: Vec<cd::Run>) -> cd::Paragraph {
        cd::Paragraph { align, runs }
    }

    fn type_of(n: &Node) -> &TextObject {
        let NodeKind::Text(t) = &n.kind else { panic!("not type: {:?}", n.kind) };
        t
    }

    /// The page maps the drawing's space (y up) to the document's (y down), as `place_pages` does.
    const PAGE: Affine = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);

    /// Artistic text opens as point type at its baseline origin, reading down the page, with a
    /// paragraph for each paragraph and its alignment, a line break inside a paragraph kept as one,
    /// and each run's font, size, weight, slant and fill.
    #[test]
    fn artistic_text_opens_as_point_type_with_its_runs() {
        let bold = cd::Run { weight: 700, italic: true, fill: Some(cd::Color::Rgb([1.0, 0.0, 0.0])), ..run("B") };
        let t = text(
            None,
            cd::Matrix([1.0, 0.0, 0.0, 1.0, 10.0, -20.0]),
            vec![para(cd::Align::Center, vec![run("Hi "), run("\n"), bold]), para(cd::Align::Right, vec![run("x")])],
        );
        let mut b = Builder::new();
        let n = b.text(&t, PAGE).unwrap();
        let obj = type_of(&n);
        assert_eq!(obj.kind, TextKind::Point);
        assert_eq!(obj.plain_text(), "Hi \u{2028}B\nx");
        // The first line's baseline starts at (10, 20) on the page, and the lines below it go down.
        let start = obj.xf * Point::ZERO;
        assert!((start.x - 10.0).abs() < 1e-9 && (start.y - 20.0).abs() < 1e-9, "{start:?}");
        assert!((obj.xf * Point::new(0.0, 1.0)).y > start.y);
        let justified: Vec<Justify> = obj.paragraph_styles().iter().map(|p| p.justify).collect();
        assert_eq!(justified, [Justify::Center, Justify::Right]);
        let styles: Vec<(&str, &str, f64)> =
            obj.runs.iter().map(|r| (r.style.font_family.as_str(), r.style.font_style.as_str(), r.style.size)).collect();
        assert_eq!(styles, [("Serif A", "Regular", 18.0), ("Serif A", "Bold Italic", 18.0), ("Serif A", "Regular", 18.0)]);
        assert_eq!(obj.runs[1].style.fill, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(obj.runs[0].style.stroke, Paint::None);
        assert!(b.notes.is_empty(), "{:?}", b.notes);
    }

    /// Paragraph text opens as area type in its frame, which hangs from the text's origin down the
    /// page.
    #[test]
    fn paragraph_text_opens_as_area_type_in_its_frame() {
        for (align, want_justify) in [(cd::Align::Justify, Justify::JustifyLeft), (cd::Align::ForceJustify, Justify::JustifyAll)] {
            let t = text(Some((200.0, 100.0)), cd::Matrix([1.0, 0.0, 0.0, 1.0, 10.0, -20.0]), vec![para(align, vec![run("one")])]);
            let n = Builder::new().text(&t, PAGE).unwrap();
            let obj = type_of(&n);
            let frame = obj.area_frame().and_then(|f| f.bounds()).unwrap();
            let want = Rect::new(10.0, 20.0, 210.0, 120.0);
            assert!([frame.x0 - want.x0, frame.y0 - want.y0, frame.x1 - want.x1, frame.y1 - want.y1].iter().all(|d| d.abs() < 1e-9), "{frame:?}");
            assert_eq!(obj.para.justify, want_justify);
        }
    }

    /// A frame with no area, non-finite dimensions or corners past the document's range opens the
    /// text as point type and sets the repair flag without adding a damage note.
    #[test]
    fn a_damaged_frame_opens_as_point_type_with_a_warning() {
        for frame in [(0.0, 100.0), (f64::NAN, 100.0), (200.0, f64::INFINITY), (200.0, 1e300)] {
            let t = text(Some(frame), cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("one")])]);
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap_or_else(|| panic!("{frame:?}: left out"));
            assert_eq!(type_of(&n).kind, TextKind::Point, "{frame:?}");
            assert!(b.text_repaired, "{frame:?}");
            assert!(b.notes.is_empty(), "{frame:?}: {:?}", b.notes);
        }
    }

    /// Damaged run sizes take the default size and set the repair flag, while a missing size
    /// takes the same default without setting it.
    #[test]
    fn damaged_sizes_are_repaired_but_missing_sizes_take_the_default() {
        for size in [Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), Some(vectorcraft_doc::MAX_COORD * 2.0), None] {
            let r = cd::Run { size, ..run("one") };
            let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r])]);
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap();
            assert_eq!(type_of(&n).runs[0].style.size, CharStyle::default().size, "{size:?}");
            assert_eq!(b.text_repaired, size.is_some(), "{size:?}");
            assert!(b.notes.is_empty(), "{size:?}: {:?}", b.notes);
        }
    }

    /// Damaged frames and sizes are named in the drawing's warnings; a missing size in a normal
    /// frame takes the default without a repair warning.
    #[test]
    fn repaired_text_is_named_in_the_warnings() {
        for (frame, size, repaired) in
            [(Some((0.0, 100.0)), None, true), (Some((200.0, 100.0)), Some(0.0), true), (Some((200.0, 100.0)), None, false)]
        {
            let r = cd::Run { size, ..run("one") };
            let layer = cd::Layer {
                name: "L".into(),
                kind: cd::LayerKind::Drawing,
                flags: cd::Flags::default(),
                objects: vec![cd::Object::Text(Box::new(text(frame, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r])])))],
                guides: vec![],
            };
            let d = cd::Drawing {
                version: 800,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
            };
            let (_, warnings, _) = super::super::build(&d, super::super::note, "pages", "bitmaps");
            assert_eq!(warnings.iter().any(|w| w == super::super::TEXT_REPAIRED), repaired, "{frame:?} {size:?}: {warnings:?}");
        }
    }

    /// Missing and blank font names use the default type's font family.
    #[test]
    fn missing_or_blank_fonts_take_the_default_family() {
        for font in [None, Some(" \t".into())] {
            let r = cd::Run { font, ..run("one") };
            let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r])]);
            let n = Builder::new().text(&t, PAGE).unwrap();
            assert_eq!(type_of(&n).runs[0].style.font_family, CharStyle::default().font_family);
        }
    }

    /// Text without characters makes no type object and no warning; text whose matrix places it
    /// nowhere or past the document's range is left out with the limits warning.
    #[test]
    fn empty_or_unplaceable_text_is_left_out() {
        let mut b = Builder::new();
        let empty = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("")]), para(cd::Align::None, vec![])]);
        assert!(b.text(&empty, PAGE).is_none());
        assert!(b.notes.is_empty(), "{:?}", b.notes);
        for m in [
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0, 1e300, 0.0],
            [f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1e200, 0.0, 0.0, 1e200, 0.0, 0.0],
        ] {
            let mut b = Builder::new();
            let t = text(None, cd::Matrix(m), vec![para(cd::Align::None, vec![run("x")])]);
            assert!(b.text(&t, PAGE).is_none(), "{m:?}");
            assert_eq!(b.notes, [Warning::TooDeep], "{m:?}");
        }
    }

    /// Text with an origin in range and a finite determinant is left out when its estimated
    /// extent is past the document's range, without reporting repairs or approximated outlines.
    #[test]
    fn text_with_an_unplaceable_extent_is_left_out() {
        let outline = cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: false,
            scale_with: false,
        };
        for size in [Some(18.0), Some(0.0)] {
            let r = cd::Run { size, outline: Some(outline.clone()), ..run("abc") };
            let t = text(None, cd::Matrix([1e100, 0.0, 0.0, 1e-100, 0.0, 0.0]), vec![para(cd::Align::None, vec![r])]);
            let mut b = Builder::new();
            assert!(b.text(&t, PAGE).is_none());
            assert_eq!(b.text_left_out, 1);
            assert_eq!(b.notes, [Warning::TooDeep]);
            assert!(!b.text_repaired);
            assert!(!b.text_strokes_approximated);
        }
    }

    /// Right-aligned point text with its origin in range is left out when its extent reaches
    /// past the negative horizontal limit.
    #[test]
    fn right_aligned_point_text_past_the_negative_limit_is_left_out() {
        let r = cd::Run { size: Some(100.0), ..run("abc") };
        let t = text(None, cd::Matrix([1.0, 0.0, 0.0, 1.0, -crate::MAX_COORD + 10.0, 0.0]), vec![para(cd::Align::Right, vec![r])]);
        assert!(in_range(PAGE * affine(&t.matrix) * Point::ZERO));
        let mut b = Builder::new();
        assert!(b.text(&t, PAGE).is_none());
        assert!(b.notes.contains(&Warning::TooDeep));
    }

    /// Point text with its origin in range is left out when automatic leading takes its estimated
    /// height past the vertical limit.
    #[test]
    fn point_text_with_automatic_leading_past_the_limit_is_left_out() {
        let r = cd::Run { size: Some(100.0), ..run("a\nb") };
        let t = text(None, cd::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -crate::MAX_COORD + 300.0]), vec![para(cd::Align::Left, vec![r])]);
        assert!(in_range(PAGE * affine(&t.matrix) * Point::ZERO));
        let mut b = Builder::new();
        assert!(b.text(&t, PAGE).is_none());
        assert!(b.notes.contains(&Warning::TooDeep));
    }

    /// Long paragraph text wraps inside a frame that is in range, so it opens as area type even
    /// when its characters on one line would reach past the document's range; the same text as
    /// artistic text is left out.
    #[test]
    fn long_text_in_a_frame_is_kept() {
        let long = cd::Run { size: Some(1000.0), ..run(&"x".repeat(5000)) };
        let framed = text(Some((200.0, 100.0)), cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![long.clone()])]);
        let mut b = Builder::new();
        let n = b.text(&framed, PAGE).unwrap_or_else(|| panic!("left out: {:?}", b.notes));
        assert!(matches!(type_of(&n).kind, TextKind::Area { .. }));
        assert!(b.notes.is_empty(), "{:?}", b.notes);
        let point = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![long])]);
        assert!(b.text(&point, PAGE).is_none());
        assert_eq!((b.text_left_out, b.notes.as_slice()), (1, [Warning::TooDeep].as_slice()));
    }

    /// A run's outline becomes the characters' stroke at the width the drawing gives it on the
    /// page: one that does not scale with the text keeps its width through a text matrix that
    /// doubles the text, and one that scales with it doubles.
    #[test]
    fn outlines_keep_their_width_on_the_page() {
        let outline = |scale_with| cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Round,
            join: cd::Join::Bevel,
            dashes: vec![2.0, 1.0],
            behind_fill: false,
            scale_with,
        };
        for (scale_with, on_page) in [(false, 1.0), (true, 2.0)] {
            let r = cd::Run { outline: Some(outline(scale_with)), ..run("x") };
            let t = text(None, cd::Matrix([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]), vec![para(cd::Align::None, vec![r])]);
            let n = Builder::new().text(&t, PAGE).unwrap();
            let obj = type_of(&n);
            let st = &obj.runs[0].style;
            // The text's own space is drawn at twice its size.
            let drawn = st.stroke_width * obj.xf.determinant().abs().sqrt();
            assert!((drawn - on_page).abs() < 1e-9, "{scale_with}: {}", st.stroke_width);
            assert_eq!((st.stroke_cap, st.stroke_join), (LineCap::Round, LineJoin::Bevel));
            assert_eq!(st.stroke.clone(), Paint::solid(Color::Gray { k: 1.0 }));
            let dash = st.stroke_dash.as_ref().map(|d| d.pattern.iter().map(|v| v * 2.0).collect::<Vec<_>>());
            assert_eq!(dash, Some(vec![2.0 * on_page, on_page]), "{scale_with}");
        }
        // Text drawn at a hundredth of its size keeps a 20 pt outline at 20 pt on the page.
        let r = cd::Run { outline: Some(cd::Outline { width: 20.0, dashes: vec![], ..outline(false) }), ..run("x") };
        let t = text(None, cd::Matrix([0.01, 0.0, 0.0, 0.01, 0.0, 0.0]), vec![para(cd::Align::None, vec![r])]);
        let n = Builder::new().text(&t, PAGE).unwrap();
        let obj = type_of(&n);
        let drawn = obj.runs[0].style.stroke_width * obj.xf.determinant().abs().sqrt();
        assert!((drawn - 20.0).abs() < 1e-9, "{drawn}");
    }

    /// An outline behind a run's fill becomes a stroke of half its width outside the glyphs, the
    /// part the fill leaves showing; without a fill it stays centred at its whole width.
    #[test]
    fn an_outline_behind_the_fill_strokes_outside_the_glyphs() {
        let outline = cd::Outline {
            width: 2.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: true,
            scale_with: false,
        };
        let filled = cd::Run { outline: Some(outline.clone()), ..run("x") };
        let unfilled = cd::Run { fill: None, outline: Some(outline), ..run("y") };
        let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![filled, unfilled])]);
        let n = Builder::new().text(&t, PAGE).unwrap();
        let styles: Vec<(f64, StrokeAlign)> = type_of(&n).runs.iter().map(|r| (r.style.stroke_width, r.style.stroke_align)).collect();
        assert_eq!(styles, [(1.0, StrokeAlign::Outside), (2.0, StrokeAlign::Center)]);
    }

    /// An outline that keeps its width on the page, on text its matrix stretches or skews, is
    /// named in the warnings; one on text that is only scaled, rotated or mirrored, or one that
    /// scales with the text, is not.
    #[test]
    fn outlines_on_stretched_text_are_named_in_the_warnings() {
        let outline = |scale_with| cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: false,
            scale_with,
        };
        let (r, s) = (0.6_f64.cos() * 2.0, 0.6_f64.sin() * 2.0);
        let cases = [
            ([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], false, true),
            ([1.0, 0.0, 0.5, 1.0, 0.0, 0.0], false, true),
            ([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], true, false),
            ([r, s, -s, r, 0.0, 0.0], false, false),
            ([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0], false, false),
        ];
        for (m, scale_with, named) in cases {
            let stroked = cd::Run { outline: Some(outline(scale_with)), ..run("x") };
            let layer = cd::Layer {
                name: "L".into(),
                kind: cd::LayerKind::Drawing,
                flags: cd::Flags::default(),
                objects: vec![cd::Object::Text(Box::new(text(None, cd::Matrix(m), vec![para(cd::Align::None, vec![stroked])])))],
                guides: vec![],
            };
            let d = cd::Drawing {
                version: 800,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
            };
            let (doc, warnings, _) = super::super::build(&d, super::super::note, "pages", "bitmaps");
            assert_eq!(doc.layers[0].children().map_or(0, |c| c.len()), 1, "{m:?}");
            assert_eq!(warnings.iter().any(|w| w == super::super::TEXT_STROKES), named, "{m:?} {scale_with}: {warnings:?}");
        }
    }

    /// Text in a clipping container opens inside the clipping group with its hidden and locked
    /// states and blend mode. Opacity is clamped to 0 through 1, with non-finite values taking 1.
    #[test]
    fn text_opens_inside_its_container_with_its_states() {
        for (opacity, want_opacity) in [(0.5_f32, 0.5), (f32::NAN, 1.0), (f32::INFINITY, 1.0), (f32::NEG_INFINITY, 1.0), (1.5, 1.0), (-0.5, 0.0)] {
            let t = cd::Text {
                opacity,
                blend: cd::Blend::Multiply,
                flags: cd::Flags { hidden: true, locked: true },
                ..text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("inside")])])
            };
            let container = cd::Shape::new(cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, None, None);
            let clip = cd::Object::Clip { container: Box::new(container), objects: vec![cd::Object::Text(Box::new(t))] };
            let nodes = Builder::new().objects(&[clip], PAGE);
            let [group] = nodes.as_slice() else { panic!("{nodes:?}") };
            let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{:?}", group.kind) };
            let [_, inside] = children.as_slice() else { panic!("{children:?}") };
            assert_eq!(type_of(inside).plain_text(), "inside");
            assert!(inside.locked);
            assert_eq!((inside.visible, inside.opacity, inside.blend), (false, want_opacity, vectorcraft_color::BlendMode::Multiply), "{opacity:?}");
        }
    }

    /// A container that loses its only text to placement limits sets `frames_emptied`, while one
    /// whose only text has no characters does not.
    #[test]
    fn a_container_losing_unplaceable_text_is_emptied_but_empty_text_is_not() {
        for (characters, matrix, emptied) in [("inside", cd::Matrix([0.0; 6]), true), ("", cd::Matrix::IDENTITY, false)] {
            let t = text(None, matrix, vec![para(cd::Align::None, vec![run(characters)])]);
            let container = cd::Shape::new(cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, None, None);
            let clip = cd::Object::Clip { container: Box::new(container), objects: vec![cd::Object::Text(Box::new(t))] };
            let mut b = Builder::new();
            let nodes = b.objects(&[clip], PAGE);
            let [group] = nodes.as_slice() else { panic!("{nodes:?}") };
            assert!(matches!(&group.kind, NodeKind::Group { clip: true, .. }));
            assert_eq!(b.frames_emptied, emptied, "{characters:?}");
            assert_eq!(b.notes.contains(&Warning::TooDeep), emptied, "{characters:?}");
        }
    }

    /// Copies of master text onto the pages take from the budget by the object, its paragraphs, its
    /// runs, their text bytes, font name bytes and their outline's dashes: longer font names or
    /// added dashes leave room for fewer copies.
    #[test]
    fn master_copies_count_their_text() {
        let empty = || para(cd::Align::None, vec![]);
        let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("abcdefghij")]), empty(), empty(), empty()]);
        let master = cd::Layer {
            name: "M".into(),
            kind: cd::LayerKind::Drawing,
            flags: cd::Flags::default(),
            objects: vec![cd::Object::Text(Box::new(t))],
            guides: vec![],
        };
        let mut d = cd::Drawing {
            version: 800,
            page_size: None,
            pages: (0..10).map(|_| cd::Page { size: None, layers: vec![] }).collect(),
            master: vec![master],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
        };
        for (font, dashes, want_copies) in
            [(Some("Serif A"), vec![], 2), (Some("Serif A"), vec![2.0, 1.0], 1), (Some("Serif A Extended"), vec![], 1), (None, vec![], 3)]
        {
            let cd::Object::Text(t) = &mut d.master[0].objects[0] else { panic!("not text") };
            t.paragraphs[0].runs[0].font = font.map(Into::into);
            t.paragraphs[0].runs[0].outline = Some(cd::Outline {
                width: 1.0,
                color: cd::Color::Gray(1.0),
                cap: cd::Cap::Butt,
                join: cd::Join::Miter,
                dashes,
                behind_fill: false,
                scale_with: false,
            });
            let mut b = Builder::new();
            b.copies_left = 48;
            let doc = b.document(&d);
            let copies = doc.layers.first().and_then(|l| l.children()).map_or(0, |c| c.len());
            assert_eq!(copies, want_copies, "master copy budget");
            assert!(b.notes.contains(&Warning::TooDeep));
        }
    }

    /// A library color used only by text becomes a spot swatch, and the run's fill names it. Its
    /// full-strength color comes from its use at the highest tint, also for a run before that use.
    #[test]
    fn a_spot_color_in_text_becomes_a_swatch() {
        let r = cd::Run { fill: Some(cd::Color::Spot { name: "Text ink".into(), tint: 0.5, look: Some([0.0, 0.0, 1.0]) }), ..run("x") };
        let full = cd::Run { fill: Some(cd::Color::Spot { name: "Text ink".into(), tint: 1.0, look: Some([1.0, 0.0, 0.0]) }), ..run("y") };
        let layer = cd::Layer {
            name: "L".into(),
            kind: cd::LayerKind::Drawing,
            flags: cd::Flags::default(),
            objects: vec![cd::Object::Text(Box::new(text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r, full])])))],
            guides: vec![],
        };
        let d = cd::Drawing {
            version: 800,
            page_size: None,
            pages: vec![cd::Page { size: None, layers: vec![layer] }],
            master: vec![],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
        };
        let doc = Builder::new().document(&d);
        let swatch = doc.swatches.iter().find(|s| s.name == "Text ink").unwrap();
        assert!(swatch.spot && swatch.paint == Paint::solid(Color::rgb(1.0, 0.0, 0.0)), "{swatch:?}");
        let kids = doc.layers[0].children().unwrap();
        let [n] = kids.as_slice() else { panic!("{kids:?}") };
        let Paint::Solid { color, swatch, tint } = &type_of(n).runs[0].style.fill else { panic!("{:?}", type_of(n).runs[0].style.fill) };
        assert_eq!((swatch.as_deref(), *tint), (Some("Text ink"), 0.5));
        assert_eq!(*color, Color::rgb(1.0, 0.0, 0.0).tinted(0.5));
    }
}
