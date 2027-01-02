//! Whether type draws anything, whatever its paints are.

use craft_geom::{Point, Rect, shapes};
use vectorcraft_doc::{AreaOptions, MAX_COORD_INFINITE, Node, NodeKind, TextKind, TextObject, TextRun};
use vectorcraft_text::{FontDb, decorations, laid_out};

/// The length in points of a frame or path that has room for the characters that another one leaves out: the largest
/// that holds text, because each of many lines can be thousands of points below the one before it.
const ROOMY_LENGTH: f64 = MAX_COORD_INFINITE;

/// The least length of the lines of a frame with room for its characters, in heights of the tallest of them: a line has
/// to be longer than its characters rise above the baseline.
const ROOMY_LINE: f64 = 20.0;

/// Does type `n` draw anything once its characters have a paint? Inline graphics count, and so do characters other than
/// white space and control characters, whether the type has room for them or not. White space counts when it is drawn
/// with an underline, a strikethrough, a tab leader, a list marker, a ruby reading or a shape of its font. Crop marks
/// count, and so does a frame or path of the type that paints. `false` for anything but type.
pub fn type_draws(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    crate::has_crop_marks(n)
        || n.type_path_shape().is_some_and(|frame| crate::type_path_draws(&frame))
        || t.runs.iter().any(holds_characters)
        || has_ink(t)
}

/// Is type `n` empty: without characters, or with only white space, and without anything that it draws
/// ([`type_draws`]) or would draw with room for all of its text? Type with another character is not empty, whether the
/// character shows or not. `false` for anything but type.
pub fn is_empty_type(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    t.runs.iter().all(|run| run.text.trim().is_empty()) && !type_draws(n) && with_room(t).is_none_or(|roomy| !has_ink(&roomy))
}

/// Which runs of `t` draw anything in the paint of their characters, once they have one. A run with a character that is
/// neither white space nor a control character counts, whether the type has room for it or not. Another run counts when
/// it is drawn with an underline, a strikethrough, a tab leader, a list marker, a ruby reading or a shape of its font.
/// So does the run of an inline graphic, which has paints of its own. The list marker of a paragraph belongs to the run
/// that starts it.
pub fn drawn_runs(t: &TextObject) -> Vec<bool> {
    let mut drawn: Vec<bool> = t.runs.iter().map(|run| run.inline.is_none() && holds_characters(run)).collect();
    // Type is laid out only for the runs that their characters do not decide.
    if drawn.iter().zip(&t.runs).all(|(&characters, run)| characters || run.text.is_empty()) {
        return drawn;
    }
    let layout = laid_out(t);
    let glyphs = layout.glyphs.iter().chain(&layout.ruby).filter(|g| !g.outline.elements().is_empty()).map(|g| g.run);
    let bars = decorations(&layout, FontDb::global(), t).into_iter().map(|(run, _)| run);
    for run in glyphs.chain(bars) {
        if let Some(drawn) = drawn.get_mut(run) {
            *drawn = true;
        }
    }
    drawn
}

/// Does the layout of `t` draw anything?
fn has_ink(t: &TextObject) -> bool {
    t.runs.iter().any(|run| !run.text.is_empty()) && crate::preview::laid_out_ink(&laid_out(t), t).is_some()
}

/// `t` with room for all of its characters. Area type gets a rectangle that holds as many lines as it needs, each as
/// long as its own frame, or as [`ROOMY_LINE`] and the indents of any paragraph, without an inset, columns or objects
/// to wrap around. Type on a path gets a long straight path. `None` for point type, which has room for all of its
/// characters.
fn with_room(t: &TextObject) -> Option<TextObject> {
    let kind = match &t.kind {
        TextKind::OnPath { .. } => TextKind::OnPath { path: shapes::line(Point::ZERO, Point::new(ROOMY_LENGTH, 0.0)), start: 0.0, end: None },
        TextKind::Area { frame } => {
            let bounds = frame.bounds()?;
            let own_line = if t.vertical { bounds.height() } else { bounds.width() };
            // A Vertical Scale over 100% makes the characters taller than their size.
            let tallest = t.runs.iter().map(|run| run.style.size * (run.style.v_scale / 100.0).max(1.0)).fold(0.0, f64::max);
            let indents = t.para_styles().map(|para| para.laid_out_left_indent() + para.first_line_indent.max(0.0) + para.right_indent);
            // A frame with a larger coordinate holds no text at all.
            let line = own_line.max(ROOMY_LINE * tallest + indents.fold(0.0, f64::max)).min(MAX_COORD_INFINITE);
            // The first line is at the origin, where coordinates are the most precise. The lines of vertical type follow each
            // other from right to left.
            let roomy = if t.vertical { Rect::new(-ROOMY_LENGTH, 0.0, 0.0, line) } else { Rect::new(0.0, 0.0, line, ROOMY_LENGTH) };
            TextKind::Area { frame: shapes::rectangle(roomy) }
        }
        TextKind::Point => return None,
    };
    let mut roomy = t.clone();
    (roomy.kind, roomy.area) = (kind, AreaOptions::default());
    roomy.wrap.clear();
    Some(roomy)
}

/// Does `run` hold a character that is neither white space nor a control character? An inline graphic is one.
fn holds_characters(run: &TextRun) -> bool {
    run.text.chars().any(|c| !c.is_whitespace() && !c.is_control())
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::marks::CROP_MARKS;
    use vectorcraft_doc::text::ParaList;
    use vectorcraft_doc::{Appearance, CharStyle, Effect, InlineArt, Justify, NodeId, RubySpan, TabAlign, TabStop, TextWrap, WrapShape};

    use super::*;

    /// Where the type of a case is set.
    #[derive(Clone, Copy, Debug)]
    enum Place {
        /// Point type, which has room for everything.
        Point,
        Vertical,
        /// An area 200 pt wide and this high.
        Area(f64),
        /// An area of vertical type this wide and 200 pt high.
        VerticalArea(f64),
        /// An open path 300 pt long, and where on it the type starts, in path lengths.
        Path(f64),
    }

    /// What the type of a case draws.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Ink {
        Shown,
        /// Only with room for all of the type.
        LeftOut,
        Nothing,
    }

    fn ink(n: &Node) -> Ink {
        match (type_draws(n), is_empty_type(n)) {
            (true, false) => Ink::Shown,
            (false, false) => Ink::LeftOut,
            (false, true) => Ink::Nothing,
            (true, true) => panic!("empty type that draws"),
        }
    }

    /// Type of `text` in `place` whose characters have no paint, changed by `change`.
    fn type_of(text: &str, place: Place, change: fn(&mut TextObject)) -> Node {
        let style = CharStyle { fill: Paint::None, stroke: Paint::None, ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(20.0, 60.0), text, style);
        t.vertical = matches!(place, Place::Vertical | Place::VerticalArea(_));
        let area = |width: f64, height: f64| TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, width, height)) };
        t.kind = match place {
            Place::Point | Place::Vertical => TextKind::Point,
            Place::Area(height) => area(200.0, height),
            Place::VerticalArea(width) => area(width, 200.0),
            Place::Path(start) => TextKind::OnPath { path: shapes::line(Point::ZERO, Point::new(300.0, 0.0)), start, end: None },
        };
        change(&mut t);
        Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
    }

    fn crop_marks() -> Effect {
        Effect { id: CROP_MARKS.into(), params: serde_json::json!({}), visible: true }
    }

    fn plain(_: &mut TextObject) {}

    fn underline(t: &mut TextObject) {
        t.runs[0].style.underline = true;
    }

    fn strike(t: &mut TextObject) {
        t.runs[0].style.strikethrough = true;
    }

    fn stop(t: &mut TextObject, leader: &str) {
        t.para.tabs = vec![TabStop { position: 100.0, align: TabAlign::Left, leader: leader.into(), align_on: '.' }];
    }

    fn leader(t: &mut TextObject) {
        stop(t, ".");
    }

    /// The last tab of right-aligned area type reaches the right edge, and its leader with it.
    fn leader_to_the_edge(t: &mut TextObject) {
        leader(t);
        t.para.tabs[0].position = 0.1;
        t.para.justify = Justify::Right;
    }

    fn list(t: &mut TextObject) {
        t.para.list = Some(ParaList::default());
    }

    fn ruby(t: &mut TextObject) {
        t.ruby = vec![RubySpan::new(0, 1, "Hi")];
    }

    /// Underlined type whose frame has an inset that leaves no room in it, however long it is.
    fn inset(t: &mut TextObject) {
        underline(t);
        t.area.inset = 150.0;
    }

    /// Underlined type whose left and right indents leave no room in its frame, nor in lines of [`ROOMY_LINE`].
    fn indents(t: &mut TextObject) {
        underline(t);
        (t.para.left_indent, t.para.right_indent) = (150.0, 150.0);
    }

    /// The same as [`indents`] with the first-line indent, in the second paragraph alone.
    fn first_line_indent(t: &mut TextObject) {
        underline(t);
        t.paras = vec![t.para.clone(); 2];
        t.paras[1].first_line_indent = 300.0;
    }

    /// Underlined type that rises further above its baseline than its frame is wide, at the largest Vertical Scale.
    fn tall(t: &mut TextObject) {
        underline(t);
        t.runs[0].style.v_scale = 10_000.0;
    }

    /// The type of [`tall`] in a frame with room for it.
    fn tall_with_room(t: &mut TextObject) {
        tall(t);
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 4000.0, 4000.0)) };
    }

    /// Small underlined type at the smallest Vertical Scale, in a frame too narrow for any line.
    fn low(t: &mut TextObject) {
        underline(t);
        (t.runs[0].style.size, t.runs[0].style.v_scale) = (4.0, 1.0);
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 0.5, 100.0)) };
    }

    /// Underlined type before a paragraph so tall that lines of [`ROOMY_LINE`] for it are longer than a frame can be.
    fn before_huge_type(t: &mut TextObject) {
        underline(t);
        t.runs.push(TextRun::new(" ", CharStyle { size: 600_000.0, v_scale: 10_000.0, ..CharStyle::default() }));
    }

    /// A list whose characters have the largest Vertical Scale.
    fn tall_list(t: &mut TextObject) {
        list(t);
        t.runs[0].style.v_scale = 10_000.0;
    }

    /// Underlined type in a frame left of the text's origin that runs inside an object around the frame.
    fn inside_an_object(t: &mut TextObject) {
        underline(t);
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(-220.0, 0.0, -20.0, 2.0)) };
        let path = shapes::rectangle(Rect::new(-230.0, -10.0, -10.0, 100.0));
        t.wrap = vec![WrapShape { path, member_ends: vec![], wrap: TextWrap { offset: 0.0, invert: true } }];
    }

    fn paint_frame(t: &mut TextObject) {
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0)));
    }

    fn mark_frame(t: &mut TextObject) {
        let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
        look.effects.push(crop_marks());
        t.type_path_paint = Some(Box::new(look));
    }

    /// Type of white space draws only a bar, a leader, a marker, a reading, or the paint or the crop marks of its frame.
    /// It is empty when it draws none of these, also with room for all of it. Words always count.
    #[test]
    fn type_of_white_space_counts_where_it_draws() {
        use Ink::{LeftOut, Nothing, Shown};
        use Place::{Area, Path, Point, Vertical, VerticalArea};

        type Case = (&'static str, Place, fn(&mut TextObject), Ink);
        let cases: [Case; _] = [
            ("", Point, underline, Nothing),
            (" \u{a0}\u{3000}\u{2028}\n ", Point, plain, Nothing),
            ("  ", Point, underline, Shown),
            ("  ", Point, strike, Shown),
            ("\u{2028}\n", Point, underline, Nothing),
            ("\t", Point, plain, Nothing),
            ("\t", Point, |t| stop(t, ""), Nothing),
            ("\t", Point, |t| stop(t, " "), Nothing),
            ("\t", Point, leader, Shown),
            (" ", Point, list, Shown),
            ("\n", Point, list, Nothing),
            (" ", Point, ruby, Shown),
            ("  ", Vertical, underline, Nothing),
            ("  ", Area(100.0), plain, Nothing),
            ("  ", Area(100.0), underline, Shown),
            ("  ", Area(2.0), plain, Nothing),
            ("  ", Area(2.0), underline, LeftOut),
            ("  ", Area(100.0), inset, LeftOut),
            ("  ", Area(100.0), indents, LeftOut),
            ("\n  ", Area(100.0), first_line_indent, LeftOut),
            ("  ", Area(2.0), tall, LeftOut),
            ("  ", Area(2.0), tall_with_room, Shown),
            ("  ", Area(2.0), low, LeftOut),
            ("  \n", Area(2.0), before_huge_type, LeftOut),
            ("  ", Area(2.0), inside_an_object, LeftOut),
            ("\t", Area(2.0), leader_to_the_edge, LeftOut),
            ("  ", VerticalArea(2.0), underline, Nothing),
            (" ", VerticalArea(2.0), list, LeftOut),
            (" ", VerticalArea(2.0), tall_list, LeftOut),
            ("  ", Path(0.0), underline, Nothing),
            (" ", Path(0.0), list, Shown),
            ("  ", Path(-0.5), underline, Nothing),
            ("\t", Path(-0.5), leader, Nothing),
            (" ", Path(-0.5), ruby, Nothing),
            (" ", Path(-0.5), list, LeftOut),
            ("", Area(100.0), paint_frame, Shown),
            ("", Area(100.0), mark_frame, Shown),
            ("  ", Area(100.0), paint_frame, Shown),
            ("  ", Path(0.0), paint_frame, Shown),
            ("word", Point, plain, Shown),
            ("word", Area(2.0), plain, Shown),
        ];
        for (row, (text, place, change, want)) in cases.into_iter().enumerate() {
            assert_eq!(ink(&type_of(text, place, change)), want, "row {row}: {text:?}, {place:?}");
        }
    }

    /// White space that draws counts after hundreds of empty lines with the largest leading too.
    #[test]
    fn type_after_many_empty_lines_is_not_empty() {
        fn far_apart(t: &mut TextObject) {
            t.runs[0].style.leading = Some(5000.0);
        }
        for lines in [199, 201] {
            let empty = "\n".repeat(lines);
            let bar = type_of(&format!("{empty}  "), Place::Area(2.0), |t| {
                underline(t);
                far_apart(t);
            });
            let marker = type_of(&format!("{empty} "), Place::VerticalArea(2.0), |t| {
                list(t);
                far_apart(t);
            });
            assert_eq!((ink(&bar), ink(&marker)), (Ink::LeftOut, Ink::LeftOut), "{lines} empty lines");
        }
    }

    /// Crop marks around type without characters draw. Control characters draw nothing, and type of them is not empty. A
    /// path is no type.
    #[test]
    fn type_with_crop_marks_or_control_characters_is_not_empty() {
        let mut marked = type_of("", Place::Area(100.0), plain);
        marked.appearance.effects.push(crop_marks());
        let control = type_of("\u{1}", Place::Point, plain);
        let path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (what, n, draws) in [("crop marks", marked, true), ("a control character", control, false), ("a path", path, false)] {
            assert_eq!((type_draws(&n), is_empty_type(&n)), (draws, false), "{what}");
        }
    }

    /// A font can have a shape for an ordinary space, which then draws it. Type that leaves the space out is not empty.
    #[test]
    fn a_space_draws_the_shape_of_its_font() {
        const FAMILY: &str = "Shapedspace Sans";
        let font = vectorcraft_text::test_fonts::one_glyph_font(FAMILY, "ShapedspaceSans-Regular", " ");
        FontDb::global().add_font(font.expect("the test font builds"));
        let places =
            [(Place::Point, Ink::Shown), (Place::Area(2.0), Ink::LeftOut), (Place::Path(0.0), Ink::Shown), (Place::Path(-0.5), Ink::LeftOut)];
        for (place, want) in places {
            let n = type_of(" ", place, |t| t.runs[0].style.font_family = FAMILY.into());
            assert_eq!(ink(&n), want, "{place:?}");
        }

        let mut t = TextObject::point(Point::ZERO, " ", CharStyle::default());
        t.runs.push(TextRun::new(" ", CharStyle { font_family: FAMILY.into(), ..CharStyle::default() }));
        assert_eq!(drawn_runs(&t), [false, true]);
    }

    /// A run of white space counts for the bar it has and for the marker of the paragraph it starts, where the type has
    /// room for them. The runs of words count, and no run counts for what another one draws.
    #[test]
    fn each_run_counts_for_what_it_draws_itself() {
        let run = |text: &str, underline: bool| TextRun::new(text, CharStyle { underline, ..CharStyle::default() });
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs = vec![run("  ", false), run("word", false), run("  ", true), run(" ", false), run("\n", true), run(" ", false)];
        assert_eq!(drawn_runs(&t), [false, true, true, false, false, false]);
        list(&mut t);
        assert_eq!(drawn_runs(&t), [true, true, true, false, false, true], "a marker starts each paragraph");
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 2.0)) };
        assert_eq!(drawn_runs(&t), [false, true, false, false, false, false], "in an area without room");
    }

    /// The run of an inline graphic counts only for what is drawn beside the graphic, such as a list marker. A run of a
    /// control character draws nothing.
    #[test]
    fn a_graphic_has_paints_of_its_own() {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs = vec![TextRun::inline(InlineArt::new("Dot"), CharStyle::default())];
        t.runs.extend(["\t", "\u{1}"].map(|text| TextRun::new(text, CharStyle::default())));
        assert_eq!(drawn_runs(&t), [false, false, false]);
        leader(&mut t);
        assert_eq!(drawn_runs(&t), [false, true, false], "the tab draws its leader");
        // The text after the marker starts at the first stop, so its tab goes to the second one.
        list(&mut t);
        t.para.tabs.push(TabStop { position: 200.0, ..t.para.tabs[0].clone() });
        assert_eq!(drawn_runs(&t), [true, true, false], "the marker stands before the graphic");
    }
}
