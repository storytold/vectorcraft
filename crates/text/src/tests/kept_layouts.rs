//! Layouts kept for the first frame: found only for an equal text object at the same stamp, taken
//! once, and limited in bytes.

use std::sync::Arc;

use craft_geom::PathData;
use kurbo::{Affine, Point};
use vectorcraft_doc::color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{
    AreaFit, CharStyle, Dash, KinsokuSet, Mojikumi, MojikumiClass, MojikumiSet, MojikumiSpacing, RubySpan, TabAlign, TabStop, TextKind, TextObject,
    TextWrap, WrapShape,
};

use crate::kept::test_shelf::{FRAMES, PER_HASH, TestShelf, bytes_of, stamp};
use crate::kept::text_bytes;
use crate::{FontDb, ListMarker, RubyReading, TextLayout, layout};

const BUDGET: usize = 1 << 30;

fn object(text: &str) -> TextObject {
    TextObject::point(Point::ZERO, text, CharStyle::default())
}

fn laid_out(t: &TextObject) -> TextLayout {
    layout(FontDb::global(), t)
}

#[test]
fn a_kept_layout_is_taken_once() {
    let at = stamp(1, true, 1);
    let t = object("Type");
    let mut shelf = TestShelf::default();
    shelf.keep(&t, at, at, laid_out(&t), BUDGET);
    let taken = shelf.take(&t.clone(), at).unwrap();
    assert_eq!(taken.glyphs.len(), 4);
    assert!(shelf.take(&t, at).is_none());
    assert_eq!(shelf.bytes(), 0);
}

#[test]
fn the_ink_boxes_of_runs_and_the_repeat_marks_count_toward_the_budget() {
    let t = object("Type");
    let layout = laid_out(&t);
    let bare = bytes_of(&t, &layout);
    let mut marked = layout.clone();
    marked.repeat_marks = vec![(0, 'a'); 100];
    assert_eq!(bytes_of(&t, &marked) - bare, 100 * size_of::<(usize, char)>());
    let mut boxed = layout.clone();
    boxed.run_ink_bounds.extend([None; 100]);
    assert_eq!(bytes_of(&t, &boxed) - bare, 100 * size_of::<Option<kurbo::Rect>>());
}

/// Type that keeps the lines its file laid it out in has its layout kept, in use or not, and is
/// another object than the same type without them.
#[test]
fn the_layout_of_type_with_its_files_lines_is_kept() {
    let at = stamp(1, true, 1);
    let mut plain = object("Small wooden boats");
    plain.kind = TextKind::Area { frame: PathData::from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, 80.0, 90.0), 0.1)) };
    let mut t = plain.clone();
    t.keep_source_lines(vec![6, 18], vec![]);
    let mut edited = t.clone();
    edited.runs[0].text.push('!');
    for t in [&t, &edited] {
        let mut shelf = TestShelf::default();
        shelf.keep(t, at, at, laid_out(t), BUDGET);
        assert!(shelf.take(&plain, at).is_none());
        assert!(shelf.take(t, at).is_some());
    }
}

#[test]
fn equal_objects_take_a_layout_each() {
    let at = stamp(1, true, 1);
    let t = object("Type");
    let mut shelf = TestShelf::default();
    shelf.keep(&t, at, at, laid_out(&t), BUDGET);
    shelf.keep(&t, at, at, laid_out(&t), BUDGET);
    assert!(shelf.take(&t, at).is_some() && shelf.take(&t, at).is_some());
    assert!(shelf.take(&t, at).is_none());
}

#[test]
fn a_changed_object_does_not_find_the_layout() {
    let at = stamp(1, true, 1);
    let t = object("Type");
    fn frame(w: f64) -> TextKind {
        TextKind::Area { frame: PathData::from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, w, 50.0), 0.1)) }
    }
    let changes: [fn(&mut TextObject); _] = [
        |t| t.runs[0].text = "Typo".into(),
        |t| t.runs[0].style.size += 1.0,
        |t| t.runs[0].style.font_family = "Inter".into(),
        |t| t.runs[0].style.font_style = "Bold".into(),
        |t| t.runs[0].style.language = Some("tr".into()),
        |t| t.xf = Affine::translate((1.0, 0.0)),
        |t| t.vertical = true,
        |t| t.para.first_line_indent = 3.0,
        |t| t.first_para_continues = true,
        |t| t.polytonic_ends.last = true,
        |t| t.area.columns = 2,
        |t| t.kind = frame(100.0),
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut shelf = TestShelf::default();
        shelf.keep(&t, at, at, laid_out(&t), BUDGET);
        let mut other = t.clone();
        change(&mut other);
        assert!(shelf.take(&other, at).is_none(), "change {i}");
        assert!(shelf.take(&t, at).is_some(), "change {i}: the object itself still finds it");
    }
    // Two frame shapes of the same size, each a text object of its own.
    let mut area = t.clone();
    area.kind = frame(100.0);
    let mut wider = t.clone();
    wider.kind = frame(120.0);
    let mut shelf = TestShelf::default();
    shelf.keep(&area, at, at, laid_out(&area), BUDGET);
    assert!(shelf.take(&wider, at).is_none());
    assert!(shelf.take(&area, at).is_some());
}

#[test]
fn a_changed_stamp_drops_the_layouts() {
    let t = object("Type");
    let at = stamp(1, true, 1);
    for later in [stamp(2, true, 1), stamp(1, false, 1), stamp(1, true, 2)] {
        let mut shelf = TestShelf::default();
        shelf.keep(&t, at, at, laid_out(&t), BUDGET);
        assert!(shelf.take(&t, later).is_none(), "{later:?}");
        assert_eq!(shelf.bytes(), 0, "{later:?}");
        assert!(shelf.take(&t, at).is_none(), "{later:?}: gone for good");
    }
}

#[test]
fn a_layout_made_while_the_stamp_changed_is_not_kept() {
    let t = object("Type");
    let mut shelf = TestShelf::default();
    shelf.keep(&t, stamp(1, true, 1), stamp(2, true, 1), laid_out(&t), BUDGET);
    assert_eq!(shelf.bytes(), 0);
    assert!(shelf.take(&t, stamp(1, true, 1)).is_none() && shelf.take(&t, stamp(2, true, 1)).is_none());
}

#[test]
fn keeping_at_a_new_stamp_lets_the_older_layouts_go() {
    let (old, new) = (stamp(1, true, 1), stamp(2, true, 1));
    let (a, b) = (object("Old"), object("New"));
    let mut shelf = TestShelf::default();
    shelf.keep(&a, old, old, laid_out(&a), BUDGET);
    shelf.keep(&b, new, new, laid_out(&b), BUDGET);
    assert!(shelf.take(&a, new).is_none());
    assert!(shelf.take(&b, new).is_some());
}

#[test]
fn the_budget_lets_the_oldest_layouts_go() {
    let at = stamp(1, true, 1);
    let (a, b, c) = (object("Abc"), object("Def"), object("Ghi"));
    let (la, lb, lc) = (laid_out(&a), laid_out(&b), laid_out(&c));
    let budget = bytes_of(&b, &lb) + bytes_of(&c, &lc);
    assert!(bytes_of(&a, &la) + budget > budget);
    let mut shelf = TestShelf::default();
    shelf.keep(&a, at, at, la, budget);
    shelf.keep(&b, at, at, lb, budget);
    shelf.keep(&c, at, at, lc, budget);
    assert!(shelf.bytes() <= budget);
    assert!(shelf.take(&a, at).is_none(), "the oldest went");
    assert!(shelf.take(&b, at).is_some() && shelf.take(&c, at).is_some());
    assert_eq!(shelf.bytes(), 0);
}

#[test]
fn a_layout_larger_than_the_budget_is_not_kept_and_lets_nothing_go() {
    let at = stamp(1, true, 1);
    let (small, large) = (object("A"), object(&"Long text ".repeat(50)));
    let (ls, ll) = (laid_out(&small), laid_out(&large));
    let budget = bytes_of(&small, &ls);
    assert!(bytes_of(&large, &ll) > budget);
    let mut shelf = TestShelf::default();
    shelf.keep(&small, at, at, ls, budget);
    shelf.keep(&large, at, at, ll, budget);
    assert!(shelf.take(&large, at).is_none());
    assert!(shelf.take(&small, at).is_some());
}

#[test]
fn a_frame_that_took_a_layout_lets_the_others_go() {
    let at = stamp(1, true, 1);
    let (a, b) = (object("Seen"), object("Out of view"));
    let mut shelf = TestShelf::default();
    shelf.keep(&a, at, at, laid_out(&a), BUDGET);
    shelf.keep(&b, at, at, laid_out(&b), BUDGET);
    shelf.frame_done();
    assert!(shelf.bytes() > 0, "a frame that took none lets none go");
    assert!(shelf.take(&a, at).is_some());
    shelf.frame_done();
    assert_eq!(shelf.bytes(), 0);
    assert!(shelf.take(&b, at).is_none());
}

#[test]
fn a_layout_with_color_art_is_not_kept() {
    let at = stamp(1, true, 1);
    let t = object("Type");
    let mut l = laid_out(&t);
    l.glyphs[0].colour = Some(std::sync::Arc::new(vectorcraft_doc::Node::group(vectorcraft_doc::NodeId(1), vec![])));
    let mut shelf = TestShelf::default();
    shelf.keep(&t, at, at, l, BUDGET);
    assert_eq!(shelf.bytes(), 0);
    assert!(shelf.take(&t, at).is_none());
}

#[test]
fn an_object_with_a_gradient_is_not_kept() {
    let at = stamp(1, true, 1);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    for stroke in [false, true] {
        let mut t = object("Type");
        if stroke {
            t.runs[0].style.stroke = gradient.clone();
        } else {
            t.runs[0].style.fill = gradient.clone();
        }
        let mut shelf = TestShelf::default();
        shelf.keep(&t, at, at, laid_out(&t), BUDGET);
        assert_eq!(shelf.bytes(), 0, "stroke: {stroke}");
    }
}

/// Objects that differ only past the hash stay few enough to compare.
#[test]
fn one_hash_holds_a_limited_number_of_layouts() {
    let at = stamp(1, true, 1);
    let objects: Vec<TextObject> = (0..PER_HASH + 2)
        .map(|i| {
            let mut t = object("Type");
            t.para.first_line_indent = i as f64;
            t
        })
        .collect();
    let mut shelf = TestShelf::default();
    for t in &objects {
        shelf.keep(t, at, at, laid_out(t), BUDGET);
    }
    let taken = objects.iter().filter(|t| shelf.take(t, at).is_some()).count();
    assert_eq!(taken, PER_HASH);
    assert_eq!(shelf.bytes(), 0);
}

#[test]
fn a_frame_still_being_drawn_keeps_the_layouts_it_may_take() {
    let at = stamp(1, true, 1);
    let (a, b) = (object("Canvas"), object("Other pane"));
    let mut shelf = TestShelf::default();
    shelf.keep(&a, at, at, laid_out(&a), BUDGET);
    shelf.keep(&b, at, at, laid_out(&b), BUDGET);
    shelf.frame_begin();
    shelf.frame_begin();
    assert!(shelf.take(&a, at).is_some());
    shelf.frame_done();
    assert!(shelf.take(&b, at).is_some(), "the other frame takes its layout after the first ends");
    shelf.keep(&a, at, at, laid_out(&a), BUDGET);
    shelf.frame_done();
    assert_eq!(shelf.bytes(), 0, "the last frame to end lets the rest go");
}

#[test]
fn frames_that_take_nothing_let_the_layouts_go() {
    let at = stamp(1, true, 1);
    let t = object("Out of view");
    let mut shelf = TestShelf::default();
    shelf.keep(&t, at, at, laid_out(&t), BUDGET);
    for _ in 1..FRAMES {
        shelf.frame_done();
    }
    assert!(shelf.bytes() > 0, "the last frame has not ended");
    // Another open starts the count again.
    shelf.keep(&t, at, at, laid_out(&t), BUDGET);
    shelf.frame_done();
    assert!(shelf.bytes() > 0, "a keep starts the count again");
    for _ in 1..FRAMES {
        shelf.frame_done();
    }
    assert_eq!(shelf.bytes(), 0);
    assert!(shelf.take(&t, at).is_none());
}

#[test]
fn the_budget_counts_frames_paths_and_markers() {
    let t = object("Type");
    let mut l = laid_out(&t);
    let plain = bytes_of(&t, &l);
    l.frames = vec![kurbo::Rect::ZERO; 1000];
    let with_frames = bytes_of(&t, &l);
    l.markers = vec![ListMarker { glyphs: 0..0, tab: 0, text: "x".repeat(1000) }];
    let with_markers = bytes_of(&t, &l);
    let mut read = l.clone();
    read.ruby_readings = vec![RubyReading { base: 0..1, run: 0, byte: 0, text: "x".repeat(1000) }];
    let mut area = t.clone();
    let wide = kurbo::BezPath::from_vec(
        std::iter::once(kurbo::PathEl::MoveTo(kurbo::Point::ZERO))
            .chain((1..1000).map(|i| kurbo::PathEl::LineTo(kurbo::Point::new(f64::from(i), 0.0))))
            .collect(),
    );
    area.kind = TextKind::Area { frame: PathData::from_bezpath(&wide) };
    let mut wrapped = t.clone();
    wrapped.wrap = vec![WrapShape { member_ends: Vec::new(), path: PathData::from_bezpath(&wide), wrap: TextWrap::default() }];
    let mut paragraphs = t.clone();
    paragraphs.paras = vec![paragraphs.para.clone(); 100];
    let mut styled = t.clone();
    styled.runs[0].style.font_family = "x".repeat(1000);
    let mut featured = t.clone();
    featured.runs[0].style.features = vec!["x".repeat(1000)];
    let mut swatched = t.clone();
    swatched.runs[0].style.fill = Paint::Solid { color: Color::BLACK, swatch: Some("x".repeat(1000)), tint: 1.0 };
    let mut dashed = t.clone();
    dashed.runs[0].style.stroke_dash = Some(Dash { pattern: vec![1.0; 1000], ..Dash::default() });
    let mut tabbed = t.clone();
    tabbed.para.tabs = vec![TabStop { position: 10.0, align: TabAlign::default(), leader: "x".repeat(1000), align_on: '.' }];
    let mut with_ruby = t.clone();
    with_ruby.ruby = vec![RubySpan::new(0, 1, "x".repeat(1000))];
    let mut from_a_file = area.clone();
    from_a_file.keep_source_lines((0..1000).collect(), (0..500).collect());
    let mut with_carets = laid_out(&t);
    let no_carets = bytes_of(&t, &with_carets);
    with_carets.glyphs[0].carets = vec![(0, 0.0); 1000];
    let anchors = 999 * size_of::<craft_geom::Anchor>();
    let counted = [
        ("frames", with_frames >= plain + 1000 * size_of::<kurbo::Rect>()),
        ("markers", with_markers >= with_frames + 1000),
        ("the frame's path", bytes_of(&area, &l) >= with_markers + anchors),
        ("the wrap's path", bytes_of(&wrapped, &l) >= with_markers + anchors),
        ("paragraphs", bytes_of(&paragraphs, &l) >= with_markers + 100 * size_of::<vectorcraft_doc::ParaStyle>()),
        ("a run's family", bytes_of(&styled, &l) >= with_markers + 900),
        ("a run's features", bytes_of(&featured, &l) >= with_markers + 1000),
        ("a swatch's name", bytes_of(&swatched, &l) >= with_markers + 1000),
        ("a stroke's dashes", bytes_of(&dashed, &l) >= with_markers + 1000 * size_of::<f64>()),
        ("a tab's leader", bytes_of(&tabbed, &l) >= with_markers + 1000),
        ("ruby text", bytes_of(&with_ruby, &l) >= with_markers + 1000),
        ("a layout's readings", bytes_of(&t, &read) >= with_markers + 1000),
        ("a file's lines", bytes_of(&from_a_file, &l) >= bytes_of(&area, &l) + 1500 * size_of::<usize>()),
        ("carets", bytes_of(&t, &with_carets) >= no_carets + 1000 * size_of::<(usize, f64)>()),
    ];
    let missed: Vec<&str> = counted.iter().filter(|(_, ok)| !ok).map(|(name, _)| *name).collect();
    assert!(missed.is_empty(), "not counted: {missed:?}");
}

#[test]
fn custom_paragraph_sets_count_toward_the_budget() {
    let mut t = object("Type");
    let plain = text_bytes(&t);

    let mut kinsoku = KinsokuSet { name: "Custom Kinsoku".into(), ..KinsokuSet::default() };
    t.para.kinsoku_set = Some(Arc::new(kinsoku.clone()));
    let empty = text_bytes(&t);
    assert!(empty > plain);
    kinsoku.cannot_start.push('。');
    kinsoku.cannot_end.push('「');
    kinsoku.hanging.push('、');
    kinsoku.inseparable.push("……".into());
    t.para.kinsoku_set = Some(Arc::new(kinsoku));
    assert!(text_bytes(&t) > empty);

    t.para.kinsoku_set = None;
    let mut mojikumi = MojikumiSet::new("Custom Mojikumi".into(), Mojikumi::default());
    t.para.mojikumi_set = Some(Arc::new(mojikumi.clone()));
    let empty = text_bytes(&t);
    assert!(empty > plain);
    let spacing = MojikumiSpacing::new(0, 250, 500, 1).unwrap();
    mojikumi.set_spacing(MojikumiClass::OpeningBracket, MojikumiClass::Hiragana, spacing);
    t.para.mojikumi_set = Some(Arc::new(mojikumi));
    assert!(text_bytes(&t) > empty);
}

fn wrap_shape(x: f64) -> WrapShape {
    let path = PathData::from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(x, 10.0, x + 20.0, 30.0), 0.1));
    WrapShape { path, member_ends: Vec::new(), wrap: TextWrap::default() }
}

/// Area type around a wrap shape, shared at `stamp(1, true, 1)`.
fn shared_area() -> (TestShelf, TextObject, Arc<TextLayout>) {
    let at = stamp(1, true, 1);
    let mut t = object("Type around a shape");
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, 100.0, 50.0), 0.1)) };
    t.wrap = vec![wrap_shape(40.0)];
    let layout = Arc::new(laid_out(&t));
    let mut shelf = TestShelf::default();
    shelf.sharing_begin();
    shelf.share(&t, at, at, &layout, BUDGET);
    (shelf, t, layout)
}

#[test]
fn a_shared_layout_is_read_again_and_again() {
    let at = stamp(1, true, 1);
    let (mut shelf, t, layout) = shared_area();
    for _ in 0..3 {
        assert!(Arc::ptr_eq(&shelf.shared(&t.clone(), at).unwrap(), &layout));
    }
    shelf.frame_begin();
    shelf.frame_done();
    assert!(shelf.shared(&t, at).is_some(), "a frame leaves it for the tool");
}

/// A change of a text object, and its name.
type Change = (&'static str, fn(&mut TextObject));

/// Every input of the key, changed on its own, finds no shared layout.
#[test]
fn a_changed_input_does_not_find_the_shared_layout() {
    let at = stamp(1, true, 1);
    let (shelf, t, _) = shared_area();
    let changes: [Change; 17] = [
        ("text", |t| t.runs[0].text = "Type around a shaPe".into()),
        ("size", |t| t.runs[0].style.size += 1.0),
        ("family", |t| t.runs[0].style.font_family = "Inter".into()),
        ("style", |t| t.runs[0].style.font_style = "Bold".into()),
        ("language", |t| t.runs[0].style.language = Some("tr".into())),
        ("placement", |t| t.xf = Affine::scale(2.0)),
        ("direction", |t| t.vertical = true),
        ("paragraph", |t| t.para.first_line_indent = 3.0),
        ("thread: continued paragraph", |t| t.first_para_continues = true),
        ("thread: list count", |t| t.list_count = 4),
        ("columns", |t| t.area.columns = 2),
        ("fit", |t| t.area.fit = AreaFit::AutoHeight),
        ("frame", |t| t.kind = TextKind::Point),
        ("ruby", |t| t.ruby = vec![RubySpan::new(0, 1, "x")]),
        ("a moved wrap shape", |t| t.wrap = vec![wrap_shape(50.0)]),
        ("another wrap shape", |t| t.wrap.push(wrap_shape(70.0))),
        ("no wrap shape", |t| t.wrap.clear()),
    ];
    for (name, change) in changes {
        let mut other = t.clone();
        change(&mut other);
        assert!(shelf.shared(&other, at).is_none(), "{name}");
    }
    for (name, later) in [("fonts", stamp(2, true, 1)), ("system fallback", stamp(1, false, 1)), ("hyphenation exceptions", stamp(1, true, 2))] {
        assert!(shelf.shared(&t, later).is_none(), "{name}");
    }
    assert!(shelf.shared(&t, at).is_some(), "the object itself still finds it");
}

#[test]
fn a_layout_made_while_the_stamp_changed_is_not_shared() {
    let (old, new) = (stamp(1, true, 1), stamp(2, true, 1));
    let t = object("Type");
    let mut shelf = TestShelf::default();
    shelf.sharing_begin();
    shelf.share(&t, old, new, &Arc::new(laid_out(&t)), BUDGET);
    assert!(shelf.shared(&t, old).is_none() && shelf.shared(&t, new).is_none());
}

/// The limits of the kept layouts hold for the shared one: its bytes, and nothing whose memory is
/// not counted.
#[test]
fn a_layout_past_the_limits_is_not_shared() {
    let at = stamp(1, true, 1);
    let t = object(&"Long text ".repeat(50));
    let layout = Arc::new(laid_out(&t));
    let budget = bytes_of(&t, &layout);
    let mut shelf = TestShelf::default();
    shelf.sharing_begin();
    shelf.share(&t, at, at, &layout, budget - 1);
    assert!(shelf.shared(&t, at).is_none(), "a byte past the budget");
    let mut gradient = object("Type");
    gradient.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    shelf.share(&gradient, at, at, &Arc::new(laid_out(&gradient)), BUDGET);
    assert!(shelf.shared(&gradient, at).is_none(), "a gradient's stops are not counted");
    let mut painted = object("Type");
    painted.type_path_paint = Some(Box::default());
    shelf.share(&painted, at, at, &Arc::new(laid_out(&painted)), BUDGET);
    assert!(shelf.shared(&painted, at).is_none(), "a type path's own paint is not counted");
    shelf.keep(&painted, at, at, laid_out(&painted), BUDGET);
    assert!(shelf.take(&painted, at).is_none(), "nor kept for the first frame");
    shelf.share(&t, at, at, &layout, budget);
    assert!(shelf.shared(&t, at).is_some(), "within the budget");
}

/// A layout that is not shared still ends the one shared before it: nothing holds that one on.
#[test]
fn a_layout_that_is_not_shared_ends_the_one_before() {
    let (at, later) = (stamp(1, true, 1), stamp(2, true, 1));
    let (before, next) = (object("Type"), object("Types"));
    let mut gradient = next.clone();
    gradient.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let rejected = [("past the budget", &next, at, 0), ("memory not counted", &gradient, at, BUDGET), ("the fonts changed", &next, later, BUDGET)];
    for (name, text, now, budget) in rejected {
        let layout = Arc::new(laid_out(&before));
        let mut shelf = TestShelf::default();
        shelf.sharing_begin();
        shelf.share(&before, at, at, &layout, BUDGET);
        assert_eq!(Arc::strong_count(&layout), 2, "{name}: shared");
        shelf.share(text, at, now, &Arc::new(laid_out(text)), budget);
        assert_eq!(Arc::strong_count(&layout), 1, "{name}");
    }
}

/// One layout is shared at a time, and only while a tool edits.
#[test]
fn the_shared_layout_goes_with_the_next_one_and_with_the_last_tool() {
    let at = stamp(1, true, 1);
    let (a, b) = (object("Type"), object("Types"));
    let (la, lb) = (Arc::new(laid_out(&a)), Arc::new(laid_out(&b)));
    let mut shelf = TestShelf::default();
    shelf.share(&a, at, at, &la, BUDGET);
    assert_eq!(Arc::strong_count(&la), 1, "no tool edits");
    shelf.sharing_begin();
    shelf.sharing_begin();
    shelf.share(&a, at, at, &la, BUDGET);
    shelf.share(&b, at, at, &lb, BUDGET);
    assert_eq!((Arc::strong_count(&la), Arc::strong_count(&lb)), (1, 2), "the next one takes its place");
    shelf.sharing_done();
    assert!(shelf.shared(&b, at).is_some(), "the other tool still edits");
    shelf.sharing_done();
    assert_eq!(Arc::strong_count(&lb), 1);
    assert!(shelf.shared(&b, at).is_none());
}

#[test]
fn a_taken_layout_stays_within_the_budget_after_many_keeps() {
    // Taken layouts leave nothing behind that a later keep has to count.
    let at = stamp(1, true, 1);
    let t = object("Type");
    let budget = bytes_of(&t, &laid_out(&t));
    let mut shelf = TestShelf::default();
    for _ in 0..50 {
        shelf.keep(&t, at, at, laid_out(&t), budget);
        assert!(shelf.take(&t, at).is_some());
        assert_eq!(shelf.bytes(), 0);
    }
}
