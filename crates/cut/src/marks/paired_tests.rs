use super::paired::{FeedEdge, Paired};
use super::{Mark, Marks};

#[test]
fn paired_bar_follows_feed_and_readback_follows_moved_paths() {
    for edge in [FeedEdge::Top, FeedEdge::Bottom, FeedEdge::Left, FeedEdge::Right] {
        let config = Paired { edge, bar: true, pairs: Some(4), size: 4., ..Paired::default() };
        let placed = config.on_artwork([400., 300.], [35., 40., 235., 190.]).unwrap();
        let mut shapes = placed.marks();
        let [x, y, r, b] = placed.extent();
        let Some(Mark::Bar([left, top, right, bottom])) = shapes.last().cloned() else { panic!("missing leading bar") };
        let vertical = matches!(edge, FeedEdge::Top | FeedEdge::Bottom);
        if vertical {
            assert!(left > x + config.size && right < r - config.size);
            assert_eq!(top, if edge == FeedEdge::Top { y } else { b - config.size });
        } else {
            assert!(top > y + config.size && bottom < b - config.size);
            assert_eq!(left, if edge == FeedEdge::Left { x } else { r - config.size });
        }
        let axis = usize::from(vertical);
        let (pairs, remainder) = shapes[..shapes.len() - 1].as_chunks::<2>();
        assert!(remainder.is_empty());
        for pair in pairs {
            let (a, z) = (pair[0].bounds(), pair[1].bounds());
            assert_eq!(a[axis], z[axis]);
            assert!(a[1 - axis] < z[1 - axis]);
        }
        for m in &mut shapes {
            if let Mark::Square(rect) | Mark::Bar(rect) = m {
                rect[0] += 5.;
                rect[2] += 5.;
            }
        }
        shapes.reverse();
        let read = Marks::from_marks(&shapes).unwrap();
        assert_eq!(read.origin_mm().0, placed.origin_mm().0 + 5.);
        assert_eq!(read.marks(), shapes.into_iter().rev().collect::<Vec<_>>());
    }
}

#[test]
fn paired_spacing_limits_the_gap_and_invalid_layouts_fail() {
    let config = Paired { pitch: 100., ..Paired::default() };
    let art = [25., 25., 130., 180.];
    let page = [200., 230.];
    let layout = config.on_artwork(page, art).unwrap();
    let shapes = layout.marks();
    assert!(shapes.iter().all(|m| matches!(m, Mark::Square(_))));
    assert_eq!(shapes.len(), 6);
    assert!(shapes[2].bounds()[1] - shapes[0].bounds()[1] <= config.pitch);
    assert!(config.on_artwork([140., 190.], art).is_err());
    assert!(Paired { pairs: Some(100), ..config }.on_artwork(page, art).is_err());
    let mut broken = shapes;
    broken.remove(1);
    assert!(Marks::from_marks(&broken).is_err());
}
