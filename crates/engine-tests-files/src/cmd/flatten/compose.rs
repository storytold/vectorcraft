use craft_geom::{Rect, shapes};
use vectorcraft_color::{Color, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::Node;

mod tests {
    use super::*;
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientStop};
    use vectorcraft_doc::{Appearance, NodeId};

    include!("../../../../engine/src/tests/support/cmd/flatten/compose/tests.rs");

    #[test]
    fn contour_container_preview_bounds_measure_visible_fill_on_members() {
        let mut child = contour_path();
        let mut group = Node::group(NodeId(2), vec![]);
        group.appearance = child.appearance.clone();
        child.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let plain = child.visual_bounds().unwrap();
        let measured = group.visual_of_measured_members([(&child, Some(plain))].into_iter(), None).unwrap();
        assert!(measured.x0 < plain.x0 - 15.0, "{measured:?}");
        assert_eq!(child.painted_by_container(&group.appearance, None), Some(measured));
        let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut group.appearance.items[0] else { panic!("expected a fill") };
        fill.visible = false;
        assert_eq!(group.visual_of_measured_members([(&child, Some(plain))].into_iter(), None), Some(plain));
        assert!(child.painted_by_container(&group.appearance, None).is_none());
    }
}
