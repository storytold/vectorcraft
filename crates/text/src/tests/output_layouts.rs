//! Layouts shared while an output is made: found for an equal text object at the same stamp until the
//! last [`OutputLayouts`] of the thread is dropped, and limited in bytes and in number.

use std::sync::Arc;

use kurbo::Point;
use vectorcraft_doc::color::{Color, ContourGradient, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{CharStyle, CompositeFont, FileFont, FileFontFace, FileFonts, TextObject};

use crate::kept::{KEPT_LAYOUTS_BUDGET, KEPT_LAYOUTS_PER_HASH, LayoutStamp, layout_bytes, text_bytes, text_hash};
use crate::output_layouts::{keep_if_current, laid_out_within};
use crate::test_fonts::{layouts_on_this_thread, steady_fonts};
use crate::{FontDb, OutputLayouts, TextLayout, laid_out, layout};

fn object(text: &str) -> TextObject {
    TextObject::point(Point::ZERO, text, CharStyle::default())
}

#[test]
fn equal_type_is_laid_out_once_until_the_last_scope_ends() {
    let _steady = steady_fonts(FontDb::global());
    let t = object("Shared layout");
    assert!(!Arc::ptr_eq(&laid_out(&t), &laid_out(&t)), "nothing is shared outside a scope");
    let outer = OutputLayouts::begin();
    let first = laid_out(&t);
    let before = layouts_on_this_thread();
    let inner = OutputLayouts::begin();
    assert!(Arc::ptr_eq(&first, &laid_out(&t.clone())));
    drop(inner);
    assert!(Arc::ptr_eq(&first, &laid_out(&t)), "the outer scope still shares it");
    assert_eq!(layouts_on_this_thread() - before, 0);
    let placed = |l: &TextLayout| l.glyphs.iter().map(|g| (g.gid, g.origin, g.advance)).collect::<Vec<_>>();
    assert_eq!(first.glyphs.len(), t.runs[0].text.len());
    assert_eq!(placed(&first), placed(&layout(FontDb::global(), &t)));
    drop(outer);
    let _next = OutputLayouts::begin();
    assert!(!Arc::ptr_eq(&first, &laid_out(&t)), "the layouts end with the last scope");
}

/// Type that differs in anything, and equal type while another document's composite fonts are lent, has a
/// layout of its own. When the loan ends, the first layout is found again.
#[test]
fn changed_type_and_changed_fonts_are_laid_out_again() {
    let db = FontDb::global();
    let _steady = steady_fonts(db);
    let _scope = OutputLayouts::begin();
    let t = object("Shared layout");
    let first = laid_out(&t);
    let mut wider = t.clone();
    wider.runs[0].style.tracking = 100.0;
    assert!(laid_out(&wider).bounds.width() > first.bounds.width());
    let lent = db.lend_composite_fonts(&[CompositeFont::new("Output layouts", "Source Sans 3", "Regular")]);
    let with_loan = laid_out(&t);
    assert!(!Arc::ptr_eq(&first, &with_loan));
    assert!(Arc::ptr_eq(&with_loan, &laid_out(&t)));
    drop(lent);
    assert!(Arc::ptr_eq(&first, &laid_out(&t)));
}

#[test]
fn a_stamp_change_during_layout_prevents_reuse() {
    let db = FontDb::global();
    let _steady = steady_fonts(db);
    let _scope = OutputLayouts::begin();
    let t = object("Shared layout");
    let stamp = LayoutStamp::now();
    let first = Arc::new(layout(db, &t));
    let _loan = db.lend_composite_fonts(&[CompositeFont::new("Output stamp test", "Source Sans 3", "Regular")]);
    let now = LayoutStamp::now();
    assert_ne!(stamp, now);
    keep_if_current((stamp, now), text_hash(&t), &t, Box::default(), &first, KEPT_LAYOUTS_BUDGET);
    assert_eq!(Arc::strong_count(&first), 1);

    let before = layouts_on_this_thread();
    let next = laid_out(&t);
    assert!(!Arc::ptr_eq(&first, &next));
    assert_eq!(layouts_on_this_thread() - before, 1);
    assert!(Arc::ptr_eq(&next, &laid_out(&t)));
}

/// Gradients, plate sources, source inks, and file fonts count toward the layout budget.
#[test]
fn gradients_and_file_fonts_count_toward_the_budget() {
    let _steady = steady_fonts(FontDb::global());
    let plain = object("Shared layout");
    let mut painted = plain.clone();
    painted.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut fill_plate = plain.clone();
    fill_plate.runs[0].style.fill_plate_source = Some(Box::new(painted.runs[0].style.fill.clone()));
    let mut stroke_plate = plain.clone();
    stroke_plate.runs[0].style.stroke_plate_source = Some(Box::new(painted.runs[0].style.fill.clone()));
    let mut carried = plain.clone();
    let font = FileFont { family: "Carried".into(), style: "Regular".into(), key: "carried".into() };
    carried.file_fonts = Some(Box::new(FileFonts::new(vec![font], "Shared layout")));
    let budget = layout_bytes(&laid_out(&plain)) + text_bytes(&plain);
    let scope = OutputLayouts::begin();
    assert!(Arc::ptr_eq(&laid_out_within(&plain, budget), &laid_out_within(&plain, budget)));
    drop(scope);
    for t in [painted, fill_plate, stroke_plate, carried] {
        let _scope = OutputLayouts::begin();
        assert!(!Arc::ptr_eq(&laid_out_within(&t, budget), &laid_out_within(&t, budget)));
        assert!(Arc::ptr_eq(&laid_out(&t), &laid_out(&t)));
    }
    for fill in [true, false] {
        let mut t = plain.clone();
        let style = &mut t.runs[0].style;
        let inks = vec![(Color::rgb(0.0, 0.0, 0.0), Some(String::from("Source ink")))];
        let unnamed_budget = budget + size_of_val(&inks) + inks.capacity() * size_of::<(Color, Option<String>)>();
        let inks = Some(Arc::new(inks));
        if fill {
            style.fill_source_inks = inks;
        } else {
            style.stroke_source_inks = inks;
        }
        let _scope = OutputLayouts::begin();
        for budget in [budget, unnamed_budget] {
            assert!(!Arc::ptr_eq(&laid_out_within(&t, budget), &laid_out_within(&t, budget)));
        }
        assert!(Arc::ptr_eq(&laid_out(&t), &laid_out(&t)));
    }
    let mut contour = GradientPaint::new(Gradient::default());
    contour.contour = Some(ContourGradient::default());
    let mut plate = plain;
    plate.runs[0].style.stroke_plate_source = Some(Box::new(Paint::Gradient(Box::new(contour))));
    let _scope = OutputLayouts::begin();
    assert!(!Arc::ptr_eq(&laid_out(&plate), &laid_out(&plate)));
}

#[test]
fn a_second_layout_that_exceeds_the_remaining_budget_is_not_kept() {
    let _steady = steady_fonts(FontDb::global());
    let first = object("First layout");
    let second = object("Second layout");
    let bytes = |t: &TextObject| layout_bytes(&laid_out(t)) + text_bytes(t);
    let budget = bytes(&first).max(bytes(&second));

    let scope = OutputLayouts::begin();
    assert!(Arc::ptr_eq(&laid_out_within(&second, budget), &laid_out_within(&second, budget)));
    drop(scope);

    let _scope = OutputLayouts::begin();
    let kept = laid_out_within(&first, budget);
    assert!(!Arc::ptr_eq(&laid_out_within(&second, budget), &laid_out_within(&second, budget)));
    assert!(Arc::ptr_eq(&kept, &laid_out_within(&first, budget)));
}

#[test]
fn type_is_laid_out_again_after_a_file_face_is_dropped() {
    struct Face;
    impl FileFontFace for Face {
        fn id(&self) -> u32 {
            0
        }

        fn bytes(&self) -> &[u8] {
            &[]
        }
    }

    let _steady = steady_fonts(FontDb::global());
    let _scope = OutputLayouts::begin();
    let face = Arc::new(Face);
    let mut t = object("Shared layout");
    let font = FileFont { family: "Carried".into(), style: "Regular".into(), key: "carried".into() };
    let mut fonts = FileFonts::new(vec![font], "Shared layout");
    fonts.bind(vec![("carried".into(), face.clone())]);
    t.file_fonts = Some(Box::new(fonts));

    let first = laid_out(&t);
    assert!(Arc::ptr_eq(&first, &laid_out(&t)));
    drop(face);
    let before = layouts_on_this_thread();
    let next = laid_out(&t);
    assert!(!Arc::ptr_eq(&first, &next));
    assert_eq!(layouts_on_this_thread() - before, 1);
    assert!(Arc::ptr_eq(&next, &laid_out(&t)));
}

/// A layout past the budget, one more under a full hash, and one whose memory is not counted are given to
/// the caller and not kept. Those kept before stay.
#[test]
fn layouts_past_the_limits_are_not_kept() {
    let _steady = steady_fonts(FontDb::global());
    let _scope = OutputLayouts::begin();
    let t = object("Shared layout");
    assert!(!Arc::ptr_eq(&laid_out_within(&t, 0), &laid_out_within(&t, 0)));
    let kept = laid_out(&t);
    let mut path_paint = object("Painted");
    path_paint.type_path_paint = Some(Box::default());
    let mut placed_fonts = object("Placed");
    placed_fonts.placed_composite_fonts = Some(vec![CompositeFont::new("Placed", "Source Sans 3", "Regular")].into());
    for t in [path_paint, placed_fonts] {
        assert!(!Arc::ptr_eq(&laid_out(&t), &laid_out(&t)), "{:?}", t.runs[0].text);
    }
    // The hash leaves tracking out.
    let tracked = |i: usize| {
        let mut t = t.clone();
        t.runs[0].style.tracking = i as f64;
        t
    };
    for i in 1..KEPT_LAYOUTS_PER_HASH {
        assert!(Arc::ptr_eq(&laid_out(&tracked(i)), &laid_out(&tracked(i))), "{i}");
    }
    let past = tracked(KEPT_LAYOUTS_PER_HASH);
    assert!(!Arc::ptr_eq(&laid_out(&past), &laid_out(&past)));
    assert!(Arc::ptr_eq(&kept, &laid_out(&t)));
}
