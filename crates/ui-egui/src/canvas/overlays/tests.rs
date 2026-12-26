use super::*;
use craft_geom::{Point, Rect};

fn view() -> CanvasView {
    CanvasView::new(ScreenRect::from_min_size(Pos2::ZERO, Vec2::new(160.0, 200.0)), Point::new(80.0, 100.0), 1.0)
}

fn tip(x: f64) -> Overlay {
    Overlay::HoverText { center: Point::new(x, 100.0), radius: 10.0, text: "Tip" }
}

/// The badge names the current rule and the other one, and flips with `enclosed`.
#[test]
fn the_badge_names_the_rule_and_the_other_one() {
    let (touching, fully) = (badge_rule(false), badge_rule(true));
    assert_eq!((touching.0.as_str(), touching.1.as_str()), (tl!("Touching"), tl!("Fully Enclosed")));
    assert_eq!(fully, (touching.1.clone(), touching.0.clone()));
    assert_ne!(name(false), name(true));
}

/// A pointer at the canvas edge keeps its badge anchored inside the canvas.
#[test]
fn the_badge_stays_inside_the_canvas() {
    let view = view();
    for pointer in [Point::new(155.0, 195.0), Point::new(5.0, 5.0), Point::new(1.0e6, -1.0e6)] {
        assert!(view.rect.contains(badge_at(&view, pointer)), "{pointer:?}");
    }
}

/// Only a distance overlay gives a measure, with its own text and colour.
#[test]
fn a_distance_gives_a_measure_with_its_label() {
    let distance = Overlay::Distance { a: Point::new(0.0, 0.0), b: Point::new(24.0, 0.0), text: "24 px".into(), color: [255, 0, 255] };
    let (measure, color) = distance_measure(&distance).unwrap();
    assert_eq!(measure, Measure::new(Point::new(0.0, 0.0), Point::new(24.0, 0.0)).labelled("24 px"));
    assert_eq!(color, data([255, 0, 255]));
    assert!(distance_measure(&Overlay::Marquee(Rect::new(0.0, 0.0, 1.0, 1.0))).is_none());
}

/// A tip disc is declared for each hover region, and none once the hover ends or while quiet.
#[test]
fn tips_follow_the_regions_and_go_quiet() {
    let view = view();
    let (list, none): (&[Overlay], &[Overlay]) = (&[tip(80.0), tip(10.0)], &[]);
    assert_eq!(tip_regions(&[none, list], &view, false).len(), 2);
    assert!(tip_regions(&[none, none], &view, false).is_empty());
    assert!(tip_regions(&[none, list], &view, true).is_empty());
}

/// A region without a size has no tip, and a region keeps its place in a zoomed view.
#[test]
fn a_tip_disc_is_scaled_by_the_zoom_and_never_empty() {
    let mut view = view();
    view.zoom = 2.0;
    let empty = Overlay::HoverText { center: Point::new(80.0, 100.0), radius: 0.0, text: "Tip" };
    let (shape, _) = tip_regions(&[&[tip(80.0), empty]], &view, false).remove(0);
    assert_eq!(shape, HitShape::circle(Pos2::new(80.0, 100.0), 20.0));
    assert_eq!(tip_regions(&[&[empty_tip()]], &view, false).len(), 0);
}

fn empty_tip() -> Overlay {
    Overlay::HoverText { center: Point::new(f64::NAN, 0.0), radius: 5.0, text: "Tip" }
}

/// The dashes of `points` in `pattern`, as `Draw::dashed` lays them out.
fn dashes_along(points: &[Pos2], pattern: Dashes) -> Vec<egui::Shape> {
    let s = egui::Stroke::new(1.0, Color32::WHITE);
    egui::Shape::dashed_line_with_offset(points, s, &[pattern.dash], &[pattern.gap], pattern.phase)
}

/// The stretches of x that horizontal dashes cover inside `lo..hi`, in order.
fn spans(shapes: &[egui::Shape], lo: f32, hi: f32) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = shapes
        .iter()
        .map(|s| match s {
            egui::Shape::LineSegment { points: [a, b], .. } => (a.x.min(b.x).max(lo), a.x.max(b.x).min(hi)),
            egui::Shape::Path(p) => {
                let b = ScreenRect::from_points(&p.points);
                (b.left().max(lo), b.right().min(hi))
            }
            other => panic!("{other:?}"),
        })
        .filter(|(a, b)| b > a)
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// A dashed line much longer than the canvas is dashed only where it shows, with the dashes on the canvas where the
/// whole line dashed in one go has them, for any phase of the pattern.
#[test]
fn a_long_dashed_line_is_dashed_only_on_the_canvas() {
    let view = view();
    let clip = view.rect.expand(8.0);
    let (lo, hi) = (view.rect.left(), view.rect.right());
    // From 1,000 points left of the canvas to 1,740 points right of it.
    let (a, b) = (Point::new(-1000.0, 100.0), Point::new(1900.0, 100.0));
    for phase in [0.0, 2.5, 6.9] {
        let pattern = Dashes::new(4.0, 3.0).phase(phase);
        let whole = dashes_along(&[view.to_screen(a), view.to_screen(b)], pattern);
        let (run, from) = visible_run(&view, a, b, clip).unwrap();
        let drawn = dashes_along(&run, dashes_from(pattern, from));
        let (want, got) = (spans(&whole, lo, hi), spans(&drawn, lo, hi));
        assert_eq!(want.len(), got.len(), "{phase}: {want:?} {got:?}");
        assert!(want.iter().zip(&got).all(|(w, g)| (w.0 - g.0).abs() < 1e-2 && (w.1 - g.1).abs() < 1e-2), "{phase}: {want:?} {got:?}");
        assert!(drawn.len() <= 30, "only the dashes on the canvas: {}", drawn.len());
    }
}

/// Ends 10,000,000,000 points away on both sides still keep the part on the canvas, dashed in whole dashes.
#[test]
fn a_dashed_line_with_far_ends_keeps_its_part_on_the_canvas() {
    let view = view();
    let pattern = Dashes::new(4.0, 3.0);
    let (run, from) = visible_run(&view, Point::new(-1e10, 100.0), Point::new(1e10, 100.0), view.rect.expand(8.0)).unwrap();
    assert!(from > 1e9, "{from}");
    let drawn = spans(&dashes_along(&run, dashes_from(pattern, from)), view.rect.left(), view.rect.right());
    assert!((20..=26).contains(&drawn.len()), "{drawn:?}");
    assert!(drawn.iter().all(|(a, b)| b - a <= 4.0 + 1e-3), "{drawn:?}");
    // Ends so far off that the clipped ends round to one point along the line still keep the canvas's width.
    let clip = view.rect.expand(8.0);
    let (run, _) = visible_run(&view, Point::new(-1e20, 100.0), Point::new(1e20, 100.0), clip).unwrap();
    assert_eq!(run, [Pos2::new(clip.left(), 100.0), Pos2::new(clip.right(), 100.0)]);
    // A slanted line keeps its slant there too.
    let (run, _) = visible_run(&view, Point::new(-1e20, -1e20), Point::new(1e20, 1e20), clip).unwrap();
    assert!(run.iter().all(|p| (p.x - p.y).abs() < 1e-3 && clip.expand(1e-2).contains(*p)), "{run:?}");
    assert!(run[0].distance(run[1]) > 200.0, "{run:?}");
    // Far-off ends off one diagonal keep the line's offset: these ends, as `f64` holds them, give a line that
    // crosses x = 0 at y = 72.35.
    let (run, _) = visible_run(&view, Point::new(-1e18, -1e18 + 100.0), Point::new(1.3e18, 1.3e18 + 100.0), clip).unwrap();
    assert!(run.iter().all(|p| (p.y - p.x - 72.35).abs() < 1e-2 && clip.expand(1e-2).contains(*p)), "{run:?}");
}

/// The line segments in `shapes`, with nested shape lists opened.
fn segments(shapes: &[egui::Shape]) -> Vec<[Pos2; 2]> {
    let mut out = Vec::new();
    for s in shapes {
        match s {
            egui::Shape::LineSegment { points, .. } => out.push(*points),
            egui::Shape::Vec(inner) => out.extend(segments(inner)),
            other => panic!("{other:?}"),
        }
    }
    out
}

/// The open polyline through `points`, shared.
fn shared(points: &[(f64, f64)]) -> Arc<BezPath> {
    let mut path = BezPath::new();
    path.move_to(points[0]);
    points[1..].iter().for_each(|p| path.line_to(*p));
    Arc::new(path)
}

fn lines_key() -> LinesKey {
    LinesKey { view: view(), pixels_per_point: 1.0, options: Default::default(), dashes: Dashes::new(4.0, 3.0), dashed_width: 1.0 }
}

/// A kept line is tessellated again only when its path, width or color or the view changed; the lines before it keep
/// their meshes, and the lines that went leave none.
#[test]
fn a_band_keeps_its_mesh_until_it_or_the_view_changes() {
    let band = |path: &Arc<BezPath>, width: f32| Overlay::Band { path: Arc::clone(path), color: [128; 3], width };
    let (a, b) = (shared(&[(20.0, 50.0), (60.0, 50.0)]), shared(&[(60.0, 50.0), (90.0, 80.0)]));
    let mut kept = KeptMeshes::default();
    let mut meshes = |list: &[Overlay], key: LinesKey| -> Vec<Arc<egui::Mesh>> {
        kept.update(&[&[], list], key);
        kept.lines.iter().map(|l| Arc::clone(&l.mesh)).collect()
    };
    let first = meshes(&[band(&a, 10.0), band(&b, 10.0)], lines_key());
    let again = meshes(&[band(&a, 10.0), band(&b, 10.0)], lines_key());
    assert!(first.iter().zip(&again).all(|(x, y)| Arc::ptr_eq(x, y)), "nothing changed");
    let wider = meshes(&[band(&a, 10.0), band(&b, 14.0)], lines_key());
    assert!(Arc::ptr_eq(&first[0], &wider[0]) && !Arc::ptr_eq(&first[1], &wider[1]), "only the wider band is new");
    let mut zoomed = lines_key();
    zoomed.view.zoom = 2.0;
    let zoomed = meshes(&[band(&a, 10.0), band(&b, 14.0)], zoomed);
    assert!(wider.iter().zip(&zoomed).all(|(x, y)| !Arc::ptr_eq(x, y)), "another view");
    let mut denser_key = lines_key();
    denser_key.view.zoom = 2.0;
    denser_key.pixels_per_point *= 2.0;
    let denser = meshes(&[band(&a, 10.0), band(&b, 14.0)], denser_key);
    assert!(zoomed.iter().zip(&denser).all(|(x, y)| !Arc::ptr_eq(x, y)), "another pixel density");
    let recolored = Overlay::Band { path: Arc::clone(&b), color: [64, 128, 192], width: 14.0 };
    let recolored = meshes(&[band(&a, 10.0), recolored], denser_key);
    assert!(Arc::ptr_eq(&denser[0], &recolored[0]), "the band in the same color keeps its mesh");
    assert!(!Arc::ptr_eq(&denser[1], &recolored[1]), "another color");
    assert_eq!(meshes(&[band(&a, 10.0)], lines_key()).len(), 1);
    assert!(meshes(&[], lines_key()).is_empty());
}

/// A band is round at its ends and corners, as the cut is: it reaches half its width past each of them and nowhere
/// farther, on a right-angled corner, where the drag turns back, and where the drag repeats its last point.
#[test]
fn a_band_is_round_at_its_ends_and_corners() {
    let key = lines_key();
    let line = [Pos2::new(40.0, 100.0), Pos2::new(80.0, 100.0)];
    for last in [(80.0, 140.0), (50.0, 100.0), (80.0, 100.0)] {
        let path = shared(&[(40.0, 100.0), (80.0, 100.0), last]);
        let shapes = line_shapes(&path, [128; 3], LineLook::Band(20.0), &key);
        let mesh = super::super::selection::tessellate(shapes, 1.0, key.options, key.view.rect);
        let solid: Vec<Pos2> = mesh.vertices.iter().filter(|v| v.color == Color32::from_rgb(128, 128, 128)).map(|v| v.pos).collect();
        let covers = |point| super::super::tests::band_covers(&mesh, point);
        assert!(covers(Pos2::new(60.0, 100.0)), "to {last:?}: the band covers the segment interior");
        assert!(covers(Pos2::new(34.0, 94.0)), "to {last:?}: the start cap is round");
        assert!(!covers(Pos2::new(60.0, 85.0)), "to {last:?}: outside the band stays uncovered");
        if last == (80.0, 140.0) {
            assert!(covers(Pos2::new(86.0, 94.0)), "the outer corner is round");
            assert!(!covers(Pos2::new(89.0, 91.0)), "the outer corner stays within the round footprint");
        }
        let points = [line[0], line[1], Pos2::new(last.0 as f32, last.1 as f32)];
        let from_line = |p: Pos2| {
            points
                .windows(2)
                .map(|w| {
                    let along = w[1] - w[0];
                    let t = if along == Vec2::ZERO { 0.0 } else { ((p - w[0]).dot(along) / along.length_sq()).clamp(0.0, 1.0) };
                    p.distance(w[0] + along * t)
                })
                .fold(f32::INFINITY, f32::min)
        };
        let farthest = solid.iter().map(|p| from_line(*p)).fold(0.0, f32::max);
        assert!(farthest < 10.5, "to {last:?}: the band reaches {farthest} points from a drag it covers 10 points of");
        let covered = ScreenRect::from_points(&solid).expand(1.0);
        for end in points {
            let tip = ScreenRect::from_center_size(end, Vec2::splat(20.0));
            assert!(covered.contains_rect(tip), "to {last:?}: {covered:?} leaves out the tip at {end:?}");
        }
    }
}

/// A line dashed in pieces, each starting as far along the pattern as the pieces before it are long, shows the dashes
/// the whole line shows, whether a piece starts within a dash or within a gap.
#[test]
fn a_line_dashed_in_pieces_dashes_as_the_whole_line_does() {
    let key = lines_key();
    let dashes =
        |x0: f64, x1: f64| line_shapes(&shared(&[(x0, 100.0), (f64::midpoint(x0, x1), 100.0), (x1, 100.0)]), [0; 3], LineLook::Dashed(x0), &key);
    let joined = |shapes: &[egui::Shape]| {
        let mut out: Vec<(f32, f32)> = vec![];
        for (a, b) in spans(shapes, 0.0, 160.0) {
            match out.last_mut() {
                Some(last) if a - last.1 < 1e-3 => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        out
    };
    let whole = joined(&dashes(0.0, 100.0));
    // 50 is 1 point into the dash that starts at 49, and 75 is in the gap after the one that starts at 70.
    let pieces = joined(&[dashes(0.0, 50.0), dashes(50.0, 75.0), dashes(75.0, 100.0)].concat());
    assert_eq!(whole.len(), pieces.len(), "{whole:?} {pieces:?}");
    assert!(whole.iter().zip(&pieces).all(|(w, p)| (w.0 - p.0).abs() < 1e-3 && (w.1 - p.1).abs() < 1e-3), "{whole:?} {pieces:?}");
}

/// A look for the tools' marks with plain colors.
fn marks_style() -> ToolMarksStyle {
    ToolMarksStyle {
        metrics: Metrics::new(),
        dark: StyleColor(Color32::BLACK),
        ink: StyleColor(Color32::WHITE),
        caret: StyleColor(Color32::BLUE),
        accent: StyleColor(Color32::BLUE),
        pad: Vec2::ZERO,
        radius: CornerRadius::ZERO,
        small: 6.0,
        large: 8.0,
    }
}

/// The circles in `shapes`, with nested shape lists opened.
fn circles(shapes: &[egui::Shape]) -> Vec<egui::epaint::CircleShape> {
    let mut out = Vec::new();
    for s in shapes {
        match s {
            egui::Shape::Circle(c) => out.push(*c),
            egui::Shape::Vec(inner) => out.extend(circles(inner)),
            _ => {}
        }
    }
    out
}

// The tools' marks size a direction handle's end with the anchors, as the canvas's anchor marks do: as wide as an
// anchor at the Path Options' anchor size with Solid and Hollow handles, and bigger as the theme's large handle end is
// than its small one with Large handles.
#[test]
#[allow(clippy::field_reassign_with_default)] // `PathOptionsSettings` is non-exhaustive: no struct literal outside its crate
fn tool_handle_ends_follow_the_anchor_size() {
    use craft::i18n::Direction;
    use craft::theme::{Contrast, Mode};
    use craft::ui::style::Ink;
    use craft::ui::testing::Frames;
    use craft::ui::testing::style::{paint_frame, tokens};

    let (view, tokens, style) = (view(), tokens(Mode::Light, Contrast::Standard), marks_style());
    let handle = Overlay::Handle { p: Point::new(80.0, 100.0), color: [0, 0, 255] };
    let mut frames = Frames::new();
    let mut end_at = |anchor: Option<f32>, handles: HandleStyle| {
        let mut options = PathOptionsSettings::default();
        options.anchor_size = anchor;
        options.handles = handles;
        let (shapes, _) = paint_frame(&mut frames, &tokens, Direction::Ltr, Ink::OnPanel, |draw| {
            paint(draw, &view, std::slice::from_ref(&handle), &options, &style);
        });
        let dots = circles(&shapes);
        assert!(!dots.is_empty(), "{handles:?} at {anchor:?}: the handle end is drawn: {shapes:?}");
        let white = dots.iter().any(|d| d.fill == Color32::WHITE);
        assert_eq!(white, handles == HandleStyle::Hollow, "{handles:?} at {anchor:?}: only a Hollow end has a white body: {dots:?}");
        dots.iter().map(|d| d.radius * 2.0).fold(0.0_f32, f32::max)
    };
    assert_eq!(end_at(None, HandleStyle::Solid), style.small, "without an anchor size, the theme's small handle end");
    assert_eq!(end_at(None, HandleStyle::Hollow), style.small, "without an anchor size, a Hollow end is the theme's small end");
    assert_eq!(end_at(None, HandleStyle::Large), style.large, "without an anchor size, a Large end is the theme's large end");
    let mut end = |anchor: f32, handles: HandleStyle| end_at(Some(anchor), handles);
    for anchor in [4.0, 9.0] {
        assert_eq!(end(anchor, HandleStyle::Solid), anchor, "a Solid end is as wide as the anchors");
        assert_eq!(end(anchor, HandleStyle::Hollow), anchor, "a Hollow end is as wide as the anchors");
        let large = end(anchor, HandleStyle::Large);
        assert!((large / anchor - style.large / style.small).abs() < 1e-5, "a Large end at {anchor} is {large} wide");
    }
}

/// A long dashed line overlay painted through `paint` gives only the dashes near the canvas, each on the line.
#[test]
fn a_long_dashed_line_overlay_paints_only_its_dashes_on_the_canvas() {
    use craft::i18n::Direction;
    use craft::theme::{Contrast, Mode};
    use craft::ui::style::Ink;
    use craft::ui::testing::Frames;
    use craft::ui::testing::style::{paint_frame, tokens};

    let view = view();
    let tokens = tokens(Mode::Light, Contrast::Standard);
    let style = marks_style();
    let line = Overlay::Line { a: Point::new(-1000.0, 100.0), b: Point::new(1900.0, 100.0), color: [255, 0, 255], dashed: true };
    let mut frames = Frames::new();
    let (shapes, _) = paint_frame(&mut frames, &tokens, Direction::Ltr, Ink::OnPanel, |draw| {
        paint(draw, &view, std::slice::from_ref(&line), &PathOptionsSettings::default(), &style);
    });
    let drawn = segments(&shapes);
    assert!(!drawn.is_empty(), "the part on the canvas is drawn");
    assert!(drawn.len() <= 40, "only the dashes near the canvas: {}", drawn.len());
    let near = view.rect.expand(32.0);
    assert!(drawn.iter().flatten().all(|p| near.contains(*p) && (p.y - 100.0).abs() < 1e-3), "{drawn:?}");
}

/// A solid line whose far end is billions of points away, as a nearly straight curve's normal is, is painted from its
/// near end to the canvas's edge, and one that never reaches the canvas is not painted.
#[test]
fn a_solid_line_with_a_far_end_is_painted_only_on_the_canvas() {
    use craft::i18n::Direction;
    use craft::theme::{Contrast, Mode};
    use craft::ui::style::Ink;
    use craft::ui::testing::Frames;
    use craft::ui::testing::style::{paint_frame, tokens};

    let view = view();
    let tokens = tokens(Mode::Light, Contrast::Standard);
    let style = marks_style();
    let mut frames = Frames::new();
    let mut painted = |line: Overlay| {
        let (shapes, _) = paint_frame(&mut frames, &tokens, Direction::Ltr, Ink::OnPanel, |draw| {
            paint(draw, &view, std::slice::from_ref(&line), &PathOptionsSettings::default(), &style);
        });
        shapes.iter().map(|shape| shape.visual_bounding_rect()).filter(|bounds| bounds.is_positive()).reduce(|a, b| a.union(b))
    };
    let near = Point::new(80.0, 100.0);
    let far = |y: f64| Point::new(3e9, y + 1e9);
    let lines =
        |a: Point, b: Point| [Overlay::Line { a, b, color: [255, 138, 0], dashed: false }, Overlay::GridLine { a, b, color: [255, 138, 0, 255] }];
    for line in lines(near, far(near.y)) {
        let bounds = painted(line.clone()).expect("the part on the canvas is painted");
        let start = view.to_screen(near);
        assert!(bounds.left_top().distance(start) < 4.0, "{line:?} starts at its near end: {bounds:?}");
        assert!(view.rect.expand(4.0).contains_rect(bounds), "{line:?} ends at the canvas's edge: {bounds:?}");
    }
    for line in lines(Point::new(0.0, 5000.0), far(5000.0)) {
        assert_eq!(painted(line.clone()), None, "{line:?} is off the canvas");
    }
}

/// The caret marks the Type tool shows at the offset `at` of the text `params` creates.
fn caret_marks(params: &serde_json::Value, at: usize) -> Vec<Overlay> {
    use serde_json::json;
    use vectorcraft_engine::{Session, ViewInfo};

    let mut session = Session::new();
    session.execute("file.new", &json!({})).unwrap();
    let id = session.execute("text.create", params).unwrap()["id"].clone();
    session.select_tool("type", ViewInfo::default()).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": id, "anchor": at, "caret": at}));
    session.overlays(ViewInfo::default()).into_iter().filter(|mark| matches!(mark, Overlay::TextCaret { .. })).collect()
}

/// The marks of a caret between left-to-right and right-to-left text.
fn split_caret() -> Vec<Overlay> {
    let text = "abc שלום";
    caret_marks(&serde_json::json!({"x": 20, "y": 100, "text": text, "size": 20}), text.find('ש').unwrap())
}

/// The caret `marks` moved by `by`.
fn moved(marks: &[Overlay], by: craft_geom::Vec2) -> Vec<Overlay> {
    marks
        .iter()
        .map(|mark| match mark {
            Overlay::TextCaret { a, b, dashed, at } => Overlay::TextCaret { a: *a + by, b: *b + by, dashed: *dashed, at: *at },
            other => panic!("{other:?}"),
        })
        .collect()
}

/// [`ToolMarks`] on a canvas whose clock only the test moves.
struct MarkFrames {
    frames: craft::ui::testing::Frames,
    /// [`ToolMarks::typing`].
    typing: bool,
}

impl MarkFrames {
    /// How long after the time asked for a pass runs, in seconds, so that rounding does not put it before that time.
    const LATE: f64 = 0.001;

    /// A canvas at rest that has shown no caret yet.
    fn new() -> Self {
        let mut frames = Self { frames: craft::ui::testing::Frames::new(), typing: true };
        frames.frames.still_clock();
        frames.frames.record_paint();
        for _ in 0..3 {
            frames.show(&[], 1);
        }
        frames
    }

    /// The strokes painted for `marks` in one frame that gets `events`, `secs` after the last one. The document is at
    /// `revision`.
    fn frame(&mut self, secs: f64, events: Vec<egui::Event>, marks: &[Overlay], revision: u64) -> Vec<(Color32, f32, Vec<Pos2>)> {
        use craft::ui::canvas::with_canvas_space;

        let typing = self.typing;
        self.frames.advance(secs);
        self.frames.frame(events, |ui| {
            with_canvas_space(ui, CanvasSpace::new(view(), 1.0), |ui| {
                let options = PathOptionsSettings::default();
                ToolMarks { common: Common::new(), overlays: marks, options, edit: Some((1, revision)), typing }.show_at(ui, view().rect);
            });
        });
        let mut paint = self.frames.take_paint().unwrap();
        paint.textures_delta.clear();
        crate::tests::labels::flat_painted_shapes(&paint.shapes)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::LineSegment { points, stroke } => Some((stroke.color, stroke.width, points.to_vec())),
                egui::Shape::Path(path) => match path.stroke.color {
                    egui::epaint::ColorMode::Solid(color) => Some((color, path.stroke.width, path.points)),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// [`Self::frame`] at the time of the last one, with no events.
    fn show(&mut self, marks: &[Overlay], revision: u64) -> Vec<(Color32, f32, Vec<Pos2>)> {
        self.frame(0.0, vec![], marks, revision)
    }

    /// How long the canvas showing `marks` waits for the next pass, in seconds, once the passes that egui asks for after
    /// an event or a change of the root environment are done.
    fn wait(&mut self, marks: &[Overlay], revision: u64) -> Option<f64> {
        for _ in 0..3 {
            self.show(marks, revision);
        }
        self.frames.repaint_delay().map(|wait| wait.as_secs_f64())
    }

    /// Shows `marks` until they turn off, and checks that nothing is painted for them then.
    fn turn_off(&mut self, marks: &[Overlay], revision: u64) {
        assert!(!self.show(marks, revision).is_empty(), "the caret shows");
        let on = self.wait(marks, revision).expect("a pass when the caret turns off");
        assert!(self.frame(on + Self::LATE, vec![], marks, revision).is_empty(), "the caret is off");
    }
}

/// The text caret blinks (#6406): all its marks turn off and on together while the tool's other marks stay, and the
/// canvas asks for a pass only when they do. The blink starts over with the caret on when the caret moves or an edit
/// leaves it in place.
#[test]
fn the_text_caret_blinks_and_starts_over_when_it_moves() {
    let carets = split_caret();
    assert_eq!(carets.len(), 3, "primary caret, alternate caret and direction tick");
    let guide = Overlay::Line { a: Point::new(10.0, 180.0), b: Point::new(150.0, 180.0), color: [255, 0, 255], dashed: false };
    let mut frames = MarkFrames::new();
    let guide_alone = frames.show(std::slice::from_ref(&guide), 1);
    assert!(!guide_alone.is_empty());
    assert_eq!(frames.wait(std::slice::from_ref(&guide), 1), None, "nothing to blink");
    for caret in &carets {
        assert!(!frames.show(std::slice::from_ref(caret), 1).is_empty(), "each caret mark paints on its own");
    }

    let marks = [carets.as_slice(), std::slice::from_ref(&guide)].concat();
    let shown = frames.show(&marks, 1);
    assert!(shown.len() > guide_alone.len(), "on when it appears");
    let on = frames.wait(&marks, 1).expect("a pass when the caret turns off");
    assert_eq!(frames.frame(on / 2.0, vec![], &marks, 1), shown, "still on before that pass");
    assert_eq!(frames.frame(on / 2.0 + MarkFrames::LATE, vec![], &marks, 1), guide_alone, "every mark of the caret is off");
    let off = frames.wait(&marks, 1).expect("a pass when the caret turns on");
    assert_eq!(frames.frame(off + MarkFrames::LATE, vec![], &marks, 1), shown, "every mark of the caret is on again");

    // A caret that moves while it is off shows at once.
    let moved = moved(&carets, craft_geom::Vec2::new(12.0, 0.0));
    let mut frames = MarkFrames::new();
    frames.turn_off(&carets, 1);
    assert!(!frames.show(&moved, 1).is_empty(), "moving it turns it on");
    frames.turn_off(&moved, 1);
    assert!(!frames.show(&moved, 2).is_empty(), "an edit turns it on where it is");
}

/// Every caret among the hidden text of an overflowing frame has the same place. A move from one to another starts the
/// blink over too.
#[test]
fn the_blink_starts_over_for_a_move_among_hidden_text() {
    let text = "one two three four five six seven eight nine ten";
    let params = serde_json::json!({"x": 20, "y": 80, "text": text, "size": 20, "area": {"width": 80, "height": 30}});
    let place = |marks: &[Overlay]| match marks {
        [Overlay::TextCaret { a, b, .. }] => (*a, *b),
        other => panic!("one caret: {other:?}"),
    };
    let (before, after) = (caret_marks(&params, text.len() - 2), caret_marks(&params, text.len() - 1));
    assert_eq!(place(&before), place(&after), "setup: both carets are in hidden text");
    let mut frames = MarkFrames::new();
    frames.turn_off(&before, 1);
    assert!(!frames.show(&after, 1).is_empty(), "the move turns the caret on");
}

/// While the keys go to another window or to another control, or with motion off, the caret stays on and asks for no
/// pass. A caret that gets the keys back starts its blink over.
#[test]
fn the_text_caret_stays_on_without_the_keys_or_motion() {
    use craft::behavior::MotionMode;
    use craft::ui::runtime::env::RootEnv;

    let marks = split_caret();
    let steady = |frames: &mut MarkFrames, why: &str| {
        for _ in 0..4 {
            assert!(!frames.frame(0.4, vec![], &marks, 1).is_empty(), "on {why}");
            assert_eq!(frames.wait(&marks, 1), None, "nothing to wait for {why}");
        }
    };
    let mut frames = MarkFrames::new();
    let full_wait = frames.wait(&marks, 1).expect("a pass when the new caret turns off");
    let assert_full_wait = |frames: &mut MarkFrames, why: &str| {
        let wait = frames.wait(&marks, 1).expect("a pass when the restarted caret turns off");
        assert!((wait - full_wait).abs() <= 0.001, "full wait {why}: {wait} vs {full_wait}");
    };
    frames.turn_off(&marks, 1);
    assert!(!frames.frame(0.0, vec![egui::Event::WindowFocused(false)], &marks, 1).is_empty(), "losing the window focus turns it on");
    steady(&mut frames, "without window focus");
    frames.frame(0.0, vec![egui::Event::WindowFocused(true)], &marks, 1);
    assert_full_wait(&mut frames, "after the window regains focus");
    frames.turn_off(&marks, 1);
    frames.typing = false;
    steady(&mut frames, "while another control has the focus");
    frames.typing = true;
    assert_full_wait(&mut frames, "after the editor regains focus");
    frames.turn_off(&marks, 1);

    let mut frames = MarkFrames::new();
    frames.frames.root(RootEnv::default().motion(MotionMode::Off));
    steady(&mut frames, "with motion off");
}

/// With the app's root values the caret stays on while the system asks for reduced motion, and blinks again when the
/// system stops asking.
#[test]
fn the_text_caret_stays_on_under_the_systems_reduced_motion() {
    use craft::ui::testing::style::report_os_reduced_motion;

    let marks = split_caret();
    let mut frames = MarkFrames::new();
    frames.frames.root(crate::app::root_env(&vectorcraft_engine::Prefs::default(), 1.0, None));
    assert!(frames.wait(&marks, 1).is_some(), "it blinks while the system gives no motion setting");

    report_os_reduced_motion(&frames.frames.ctx, true);
    for _ in 0..4 {
        assert!(!frames.frame(0.4, vec![], &marks, 1).is_empty(), "on under reduced motion");
        assert_eq!(frames.wait(&marks, 1), None, "nothing to wait for under reduced motion");
    }

    report_os_reduced_motion(&frames.frames.ctx, false);
    assert!(frames.wait(&marks, 1).is_some(), "it blinks again with full motion");
}

/// A fully clipped caret or a caret with coincident ends asks for no pass.
#[test]
fn a_text_caret_off_the_canvas_asks_for_no_pass() {
    let caret = split_caret();
    let mut frames = MarkFrames::new();
    assert!(frames.wait(&caret, 1).is_some(), "setup: this caret blinks");
    assert_eq!(frames.wait(&moved(&caret, craft_geom::Vec2::new(0.0, 1000.0)), 1), None);
    let point = Point::new(80.0, 80.0);
    let collapsed = [Overlay::TextCaret { a: point, b: point, dashed: false, at: 0 }];
    assert_eq!(frames.wait(&collapsed, 1), None, "a caret with coincident ends asks for no pass");

    let caret_at = |x, dashed| [Overlay::TextCaret { a: Point::new(x, 80.0), b: Point::new(x, 120.0), dashed, at: 0 }];
    let width = frames.show(&caret_at(80.0, false), 1).iter().map(|(_, width, _)| *width).reduce(f32::max).expect("a painted caret stroke");
    let edge = view().rect.right();
    let x = f64::from(edge + width / 4.0);
    assert!(frames.wait(&caret_at(x, false), 1).is_some(), "a caret with part of its stroke inside the canvas asks for a pass");
    let x = f64::from(edge + width / 2.0 + 0.5);
    assert_eq!(frames.wait(&caret_at(x, false), 1), None, "a fully clipped caret just past the edge asks for no pass");
    let x = f64::from(edge + width * 0.75);
    assert!(frames.wait(&caret_at(x, true), 1).is_some(), "a dashed caret within one stroke width of the edge asks for a pass");
    let x = f64::from(edge + width + 0.5);
    assert_eq!(frames.wait(&caret_at(x, true), 1), None, "a dashed caret beyond one stroke width of the edge asks for no pass");
}

#[test]
fn the_split_caret_uses_theme_ink_and_halo_for_each_mark() {
    use craft::i18n::Direction;
    use craft::theme::{Contrast, ControlSize, Mode, Variant};
    use craft::ui::style::{Ink, rgba_color};
    use craft::ui::testing::Frames;
    use craft::ui::testing::style::{paint_frame, tokens, with_cx};

    let marks = split_caret();
    assert_eq!(marks.len(), 3, "primary caret, alternate caret and direction tick");
    assert_eq!(marks.iter().filter(|mark| matches!(mark, Overlay::TextCaret { dashed: true, .. })).count(), 1);

    for (mode, contrast) in [(Mode::Light, Contrast::Standard), (Mode::Dark, Contrast::High)] {
        let tokens = tokens(mode, contrast);
        let ink = rgba_color(tokens.color.overlay.caret);
        let halo = rgba_color(tokens.color.overlay.halo);
        let mut frames = Frames::new();
        let style = with_cx(&frames.ctx, &tokens, Variant::GHOST, ControlSize::Md, |cx| ToolMarks::style(cx, ToolMarksStyleKey));
        let mut paint_marks = |marks: &[Overlay]| {
            let (shapes, _) = paint_frame(&mut frames, &tokens, Direction::Ltr, Ink::OnPanel, |draw| {
                paint(draw, &view(), marks, &PathOptionsSettings::default(), &style);
            });
            shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::LineSegment { stroke, .. } => Some((stroke.color, stroke.width)),
                    egui::Shape::Path(path) => match path.stroke.color {
                        egui::epaint::ColorMode::Solid(color) => Some((color, path.stroke.width)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for mark in &marks {
            let strokes = paint_marks(std::slice::from_ref(mark));
            let widest = |wanted| strokes.iter().filter(|(color, _)| *color == wanted).map(|(_, width)| *width).reduce(f32::max);
            assert!(matches!((widest(halo), widest(ink)), (Some(outer), Some(inner)) if outer > inner), "the theme's halo and ink mark {mark:?}");
        }
        let strokes = paint_marks(&marks);
        let ink_start = strokes.iter().position(|(color, _)| *color == ink).unwrap();
        let halo_end = strokes.iter().rposition(|(color, _)| *color == halo).unwrap();
        assert!(halo_end < ink_start, "the tick's halo stays behind the primary caret's ink");
    }
}

/// A turned view clips the line to the canvas too, and a line off the canvas or with an end that is not finite draws
/// nothing.
#[test]
fn a_dashed_line_off_the_canvas_draws_nothing() {
    let mut view = view();
    view.rotation = 0.3;
    let clip = view.rect.expand(8.0);
    let (run, _) = visible_run(&view, Point::new(-1e6, 100.0), Point::new(1e6, 100.0), clip).unwrap();
    // test-lint: allow all-unguarded a run is always its two ends
    assert!(run.iter().all(|p| clip.expand(1e-2).contains(*p)), "{run:?}");
    assert!(visible_run(&view, Point::new(-1e6, 5000.0), Point::new(1e6, 5000.0), clip).is_none());
    assert!(visible_run(&view, Point::new(0.0, 100.0), Point::new(f64::INFINITY, 100.0), clip).is_none());
    assert!(visible_run(&view, Point::new(f64::NAN, 100.0), Point::new(10.0, 100.0), clip).is_none());
}

#[test]
fn cached_grid_marks_follow_the_current_preference_before_paint_and_announcement() {
    use craft::i18n::Direction;
    use craft::theme::{Contrast, Mode};
    use craft::ui::style::Ink;
    use craft::ui::testing::Frames;
    use craft::ui::testing::style::{paint_frame, tokens};

    let grid = Overlay::GridSnapGuide { a: Point::new(40.0, 20.0), b: Point::new(40.0, 80.0), color: [0, 0, 255] };
    let cached = [grid, tip(80.0)];
    let (view, tokens, style) = (view(), tokens(Mode::Light, Contrast::Standard), marks_style());
    let mut frames = Frames::new();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    for (frame, (enabled, changed)) in [(true, true), (true, false), (false, true), (false, false), (true, true)].into_iter().enumerate() {
        let visible = visible_grid_marks(&cached, enabled);
        assert!(visible.iter().any(|o| matches!(o, Overlay::HoverText { .. })), "other feedback survives");
        let (shapes, _) = paint_frame(&mut frames, &tokens, Direction::Ltr, Ink::OnPanel, |draw| {
            paint(draw, &view, visible.iter(), &PathOptionsSettings::default(), &style);
        });
        assert_eq!(!shapes.is_empty(), enabled, "cached grid feedback obeys the current preference");
        let input = egui::RawInput { time: Some(10.0 * (frame + 1) as f64), ..Default::default() };
        let output = crate::testing::part_frame(&mut app, &ctx, input, |_, ui| announce_grid_snap(ui, &visible, true));
        let nodes = output.platform_output.accesskit_update.expect("the frame publishes accessibility nodes").nodes;
        let expected = if enabled { "Snapped to a vertical gridline" } else { "No longer aligned to the grid" };
        assert_eq!(
            nodes.iter().any(|(_, node)| {
                node.role() == egui::accesskit::Role::Status
                    && node.live() == Some(egui::accesskit::Live::Polite)
                    && node.label().is_some_and(|label| label.contains(expected))
            }),
            changed,
            "the live status follows visibility without repeating: {nodes:?}"
        );
    }
    assert!(visible_grid_marks(&[], false).is_empty());
}

#[test]
fn grid_snap_guides_cover_whole_pixels_at_fractional_canvas_offsets() {
    use craft::i18n::Direction;
    use craft::theme::{Contrast, Mode};
    use craft::ui::style::Ink;
    use craft::ui::testing::Frames;
    use craft::ui::testing::style::{paint_frame, tokens};

    let (view, tokens, style) = (view(), tokens(Mode::Light, Contrast::Standard), marks_style());
    let color = [255, 0, 255];
    let ink = Color32::from_rgb(color[0], color[1], color[2]);
    for scale in [1.0, 1.25, 2.0] {
        let mut frames = Frames::new();
        frames.pixels_per_point(scale);
        for phase in [0.15, 0.45, 0.65] {
            let x = 80.0 + phase / f64::from(scale);
            let y = 100.0 + phase / f64::from(scale);
            for (vertical, a, b) in
                [(true, Point::new(x, y - 32.0), Point::new(x, y + 32.0)), (false, Point::new(x - 32.0, y), Point::new(x + 32.0, y))]
            {
                let mut width = 0.0;
                let mut gap = 0.0;
                let (shapes, _) = paint_frame(&mut frames, &tokens, Direction::Ltr, Ink::OnPanel, |draw| {
                    width = (draw.width(StrokeWidth::Thin) * scale).round().max(1.0);
                    gap = (draw.dashes().gap * scale).round().max(1.0);
                    paint(draw, &view, &[Overlay::GridSnapGuide { a, b, color }], &PathOptionsSettings::default(), &style);
                });
                let dots: Vec<_> = shapes
                    .iter()
                    .filter_map(|shape| if let egui::Shape::Mesh(mesh) = shape { Some(mesh) } else { None })
                    .flat_map(|mesh| mesh.vertices.as_chunks::<4>().0)
                    .filter(|vertices| vertices.iter().all(|vertex| vertex.color == ink))
                    .map(|vertices| ScreenRect::from_points(&vertices.iter().map(|vertex| vertex.pos * scale).collect::<Vec<_>>()))
                    .collect();
                assert!(dots.len() > 1, "the guide has opaque dots at {scale} pixels per point, phase {phase}, vertical: {vertical}");
                for dot in &dots {
                    for edge in [dot.left(), dot.right(), dot.top(), dot.bottom()] {
                        assert!((edge - edge.round()).abs() < 0.001, "dot edge lies on a physical pixel: {edge}");
                    }
                    assert!((dot.width() - width).abs() < 0.001 && (dot.height() - width).abs() < 0.001, "the dot uses the thin stroke width");
                }
                for pair in dots.windows(2) {
                    let spacing = if vertical { pair[1].top() - pair[0].bottom() } else { pair[1].left() - pair[0].right() };
                    assert!((spacing - gap).abs() < 0.001, "the dots keep the theme's gap");
                }
            }
        }
    }
}
