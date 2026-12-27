//! Whole-point advances (Fractional Widths off, System Layout on) through Type › Scale Text
//! Attributes ([`TextObject::whole_width`]).
use super::*;
use vectorcraft_doc::AreaOptions;

/// Each line's characters, and two points of each glyph on the page.
fn on_page(t: &TextObject) -> (Vec<(usize, usize)>, Vec<Point>) {
    let l = layout(db(), t);
    let at = |g: &PositionedGlyph| [Point::ZERO, Point::new(400.0, 700.0)].map(|p| t.xf * (g.xf * p));
    (l.lines.iter().map(|l| (l.start, l.end)).collect(), l.glyphs.iter().flat_map(at).collect())
}

fn cases() -> Vec<(&'static str, TextObject)> {
    let with = |text: &str, set: fn(&mut CharStyle)| {
        let mut st = style(13.0);
        set(&mut st);
        point(text, st)
    };
    let vertical = |t: TextObject| TextObject { vertical: true, ..t };
    let frame = Rect::new(0.0, 0.0, 150.0, 200.0);
    let mut inset = area(LOREM, style(9.0), frame, Justify::Left);
    inset.area = AreaOptions { inset: 7.0, ..Default::default() };
    let mut on_path = with("Office AVATAR", |_| ());
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (300.0, 0.0)).to_path(0.1)), start: 0.1, end: None };
    vec![
        ("point type", with("Office illusion AVATAR", |_| ())),
        ("tracked", with("Office illusion", |s| s.tracking = 40.0)),
        ("kerned", with("AVATAR", |s| s.kerning = Some(-60.0))),
        ("Insert Aki", with("Office", |s| (s.aki_left, s.aki_right) = (100.0, 250.0))),
        ("small", with("Office illusion", |s| s.size = 0.8)),
        ("warichu", with("Office illusion", |s| (s.warichu, s.tracking) = (true, 30.0))),
        ("turned by 180", with("Office AVATAR", |s| s.rotation = 180.0)),
        ("justified", area(LOREM, style(9.0), frame, Justify::JustifyLeft)),
        ("inset", inset),
        ("on a path", on_path.clone()),
        ("vertical", vertical(with("Office 12 § To", |_| ()))),
        ("vertical with Insert Aki", vertical(with("a12§", |s| s.aki_left = 250.0))),
        ("vertical area", vertical(area(LOREM, style(9.0), frame, Justify::Left))),
        ("vertical on a path", vertical(on_path)),
    ]
}

/// #14902: Scale Text Attributes keeps type with whole-point advances as it is drawn: each advance stays
/// the same whole number of the points it was counted in. Rounded again at the new size, the
/// letters moved.
#[test]
fn scale_text_attributes_keeps_whole_point_advances() {
    let turned = Affine::translate((40.0, 60.0)) * Affine::rotate(0.4);
    let scales = [Affine::scale(1.5), turned * Affine::scale(1.3), Affine::scale(0.4), turned * Affine::scale_non_uniform(-3.0, 1.5)];
    let mut moved = vec![];
    for (name, t) in cases() {
        for system_layout in [false, true] {
            for (i, xf) in scales.into_iter().enumerate() {
                let mut t = TextObject { xf, ..t.clone() };
                let fractional = on_page(&t);
                t.set_whole_widths(system_layout, system_layout);
                let before = on_page(&t);
                assert_ne!(before, fractional, "{name}: whole-point advances change nothing");
                assert_eq!(t.try_scale_text_attributes(), Ok(true), "{name}");
                let after = on_page(&t);
                assert_eq!(after.1.len(), before.1.len(), "{name}");
                let apart = before.1.iter().zip(&after.1).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
                if after.0 != before.0 || apart > 1e-6 {
                    moved.push(format!("{name}, scale {i}, System Layout {system_layout}: {apart:.3} pt"));
                }
            }
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}

#[test]
fn a_turned_glyph_is_centered_in_its_rounded_cell() {
    let st = CharStyle { rotation: 30.0, ..style(13.0) };
    let mut t = point("V", st);
    let flat = layout(db(), &t);
    t.set_whole_widths(false, false);
    let rounded = layout(db(), &t);
    let (a, b) = (&flat.glyphs[0], &rounded.glyphs[0]);
    assert!((a.advance - b.advance).abs() > 1e-6);
    assert_eq!(b.advance, a.advance.round());
    let moved = b.xf * b.pivot - a.xf * a.pivot;
    assert!((moved.x - (b.advance - a.advance) * 0.5).abs() < 1e-6 && moved.y.abs() < 1e-6);
}

/// Type with fractional advances has no such width to keep, and type that gets fractional advances
/// back forgets it.
#[test]
fn only_whole_point_advances_keep_a_width() {
    let mut t = point("Office", style(13.0));
    t.xf = Affine::scale(1.5);
    assert_eq!(t.try_scale_text_attributes(), Ok(true));
    assert_eq!((t.whole_width, t.whole_widths()), (1.0, None));

    t.set_whole_widths(false, false);
    t.xf = Affine::scale(1.5);
    assert_eq!(t.try_scale_text_attributes(), Ok(true));
    let kept = t.whole_widths();
    assert!(kept.is_some_and(|w| w > 1.0), "{kept:?}");
    t.set_whole_widths(true, false);
    assert_eq!(t.whole_widths(), kept, "the advances are still whole points");
    t.set_whole_widths(false, true);
    t.set_whole_widths(false, false);
    assert_eq!(t.whole_widths(), Some(1.0));
    // Fractional advances with a width, as only a damaged file has.
    (t.fractional_widths, t.whole_width) = (true, 2.0);
    t.set_whole_widths(false, false);
    assert_eq!(t.whole_widths(), Some(1.0));
    for width in [0.0, -2.0, f64::NAN, f64::INFINITY] {
        t.whole_width = width;
        assert_eq!(t.whole_widths(), Some(1.0));
    }
}
