fn contour_path() -> Node {
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { direction: ContourDirection::Outward, distance: 20.0, ..Default::default() });
    let paint = GradientPaint { contour, ..GradientPaint::new(gradient) };
    Node::path(
        NodeId(1),
        shapes::rectangle(Rect::new(60.0, 60.0, 160.0, 160.0)),
        Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0),
    )
}
