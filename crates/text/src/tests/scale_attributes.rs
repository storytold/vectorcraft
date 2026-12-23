//! Type › Scale Text Attributes ([`TextObject::try_scale_text_attributes`]): the type is laid out
//! on the page as before the object's scale went into its attributes.
use super::*;
use vectorcraft_doc::text::{Bullet, ParaList, TabAlign, TabStop};
use vectorcraft_doc::{AreaOptions, FirstBaseline, InlineArt, ParaStyle};

const WORDS: &str = "Bright river stones mark a gentle path past old trees and quiet meadows.";
const FRAME: Rect = Rect::new(0.0, 0.0, 150.0, 120.0);

/// Each line's characters, and two points of each glyph on the page.
fn on_page(t: &TextObject) -> (Vec<(usize, usize)>, bool, Vec<Point>) {
    let l = layout(db(), t);
    let at = |g: &PositionedGlyph| [Point::ZERO, Point::new(400.0, 700.0)].map(|p| t.xf * (g.xf * p));
    (l.lines.iter().map(|l| (l.start, l.end)).collect(), l.overflow, l.glyphs.iter().flat_map(at).collect())
}

fn stop(position: f64) -> TabStop {
    TabStop { position, align: TabAlign::Left, leader: ".".into(), align_on: '.' }
}

/// Type with each length that isn't a character's, by its name.
fn cases() -> Vec<(&'static str, TextObject)> {
    let framed = |options: AreaOptions| {
        let mut t = area(WORDS, style(9.0), FRAME, Justify::Left);
        t.area = options;
        t
    };
    let with = |mut t: TextObject, para: ParaStyle| {
        t.para = para;
        t
    };
    let lines = |text: &str| point(text, style(14.0));
    let list = |level| Some(ParaList::bulleted(Bullet::Dot).at_level(level));
    let mut own = lines("One\nTwo\nThree");
    own.paras = (0..3).map(|i| ParaStyle { left_indent: 7.0 * f64::from(i), ..Default::default() }).collect();
    let mut inline = lines("ab");
    inline.runs.insert(
        1,
        TextRun::inline(InlineArt { baseline_shift: 5.0, bounds: Some(Rect::new(0.0, 0.0, 30.0, 20.0)), ..InlineArt::new("Mark") }, style(14.0)),
    );
    let mut on_path = lines("Office");
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), 60.0).to_path(0.01)), start: 0.0, end: None };
    on_path.path_spacing = -12.0;
    let cells = AreaOptions { rows: 2, columns: 2, gutter: 14.0, ..Default::default() };
    vec![
        ("space after", with(lines("One\nTwo\nThree"), ParaStyle { space_after: 10.0, ..Default::default() })),
        ("space before", with(lines("One\nTwo\nThree"), ParaStyle { space_before: 10.0, ..Default::default() })),
        ("left indent", with(framed(Default::default()), ParaStyle { left_indent: 20.0, ..Default::default() })),
        ("right indent", with(framed(Default::default()), ParaStyle { right_indent: 30.0, ..Default::default() })),
        ("first-line indent", with(framed(Default::default()), ParaStyle { first_line_indent: 15.0, ..Default::default() })),
        ("own indents", own),
        ("list", with(lines("One\nTwo"), ParaStyle { list: list(1), left_indent: 18.0, first_line_indent: -18.0, ..Default::default() })),
        ("list level", with(lines("One\nTwo"), ParaStyle { list: list(3), ..Default::default() })),
        ("tab stops", with(lines("a\t12\tb\nOffice\t3\tc"), ParaStyle { tabs: vec![stop(60.0), stop(120.0)], ..Default::default() })),
        ("implicit tab stops", lines("a\tb\nOffice\tc")),
        ("gutters alike", framed(cells.clone())),
        ("gutters apart", framed(AreaOptions { row_gutter: Some(30.0), ..cells })),
        ("inset", framed(AreaOptions { inset: 10.0, ..Default::default() })),
        ("first baseline", framed(AreaOptions { first_baseline: FirstBaseline::Fixed, first_baseline_min: 25.0, ..Default::default() })),
        ("inline graphic shift", inline),
        ("path spacing", on_path),
    ]
}

/// #14332: indents, paragraph spacing, tab stops, gutters, the inset, the first baseline, the shift
/// of an inline graphic and the spacing on a path take the scale the characters take.
#[test]
fn scale_text_attributes_keeps_type_where_it_was() {
    let turned = Affine::translate((40.0, 60.0)) * Affine::rotate(0.4);
    let scales = [
        ("even", Affine::scale(1.8), true),
        ("smaller", turned * Affine::scale(0.5), true),
        ("mirrored", turned * Affine::scale_non_uniform(-1.5, 1.5), true),
        ("wide", Affine::scale_non_uniform(2.0, 1.0), false),
        ("tall and skewed", turned * Affine::skew(0.3, 0.0) * Affine::scale_non_uniform(0.7, 1.6), false),
    ];
    let mut moved = vec![];
    for (name, t) in cases() {
        for vertical in [false, true] {
            for (scale, xf, even) in scales {
                // An inline graphic keeps its own proportions, so it can't show an uneven scale.
                if !even && (vertical || name == "inline graphic shift") {
                    continue;
                }
                let mut t = TextObject { vertical, xf, ..t.clone() };
                let (lines, overflow, points) = on_page(&t);
                assert!(!points.is_empty(), "{name} draws nothing");
                assert_eq!(t.try_scale_text_attributes(), Ok(true), "{name}, {scale}");
                let (now_lines, now_overflow, now) = on_page(&t);
                let apart = points.iter().zip(&now).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
                if lines != now_lines || overflow != now_overflow || points.len() != now.len() || apart > 1e-6 {
                    moved.push(format!("{name}, {scale}, vertical {vertical}: {apart:.3} pt, lines {lines:?} became {now_lines:?}"));
                }
            }
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}

/// Lengths that place nothing stay the defaults, so plain type stays plain, and one inset for four
/// sides leaves an uneven stretch on the object.
#[test]
fn scale_text_attributes_leaves_unused_lengths_and_a_stretched_inset() {
    let mut t = area(WORDS, style(9.0), FRAME, Justify::Left);
    let (para, options) = (t.para.clone(), t.area.clone());
    t.xf = Affine::scale_non_uniform(3.0, 2.0);
    assert_eq!(t.try_scale_text_attributes(), Ok(true));
    assert_eq!((&t.para, &t.area, t.xf), (&para, &options, Affine::IDENTITY));

    t.area.inset = 10.0;
    t.xf = Affine::scale_non_uniform(3.0, 2.0);
    assert_eq!(t.try_scale_text_attributes(), Ok(true));
    let left = t.style_scale().unwrap();
    assert!((left.points - 1.0).abs() < 1e-9 && (left.horizontal - 1.5).abs() < 1e-9, "{left:?}");
}
