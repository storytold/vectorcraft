fn paint(kind: GradientKind, angle: f64) -> GradientPaint {
    let mut gp = GradientPaint::new(Gradient { kind, ..Gradient::default() });
    gp.angle = angle;
    gp
}
