/// The upright lines painted in `panel`, each as its two ends.
fn upright_lines(panel: &mut Panel) -> Vec<[egui::Pos2; 2]> {
    let (shapes, _) = panel.paint_at(1.0);
    shapes
        .iter()
        .filter_map(|s| match s {
            egui::Shape::LineSegment { points, .. } if (points[0].x - points[1].x).abs() < 0.5 && (points[0].y - points[1].y).abs() > 1.0 => {
                Some(*points)
            }
            _ => None,
        })
        .collect()
}

/// The last control of each Align panel row.
const ALIGN_ROW_ENDS: [&str; 4] = ["Vertical Align Bottom", "Horizontal Distribute Right", "Distribute Spacing", "Align to Artboard"];

/// The controls of [`ALIGN_ROW_ENDS`] that the Align panel at `place` cuts off compared with a 600 pt floating panel
/// ([`crate::tests::panel_harness::Shown::cut_off`]).
fn align_controls_cut_off(place: Place) -> Vec<String> {
    let wide = floated(app_with_rect(), "align", "en", Place::Floating(600.0), &ALIGN_ROW_ENDS);
    floated(app_with_rect(), "align", "en", place, &ALIGN_ROW_ENDS).cut_off(&wide, &ALIGN_ROW_ENDS)
}
