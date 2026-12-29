use super::*;
use kurbo::{BezPath, Point, Shape};
use vectorcraft_doc::{LineCap, StrokeLayer};

#[test]
fn contour_stroke_samples_touching_collinear_subpaths() {
    use crate::contour::ContourRaster;
    use craft_geom::{FillRule, PathData};
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};

    let mut compound = BezPath::new();
    for i in 0..2050 {
        compound.move_to((f64::from(i), 0.0));
        compound.line_to((f64::from(i + 1), 0.0));
    }
    let mut st = StrokeLayer::new(vectorcraft_color::Paint::solid(Color::BLACK), 12.0);
    st.cap = LineCap::Butt;
    let region = contour_region(&PathData::from_bezpath(&compound), FillRule::NonZero, &st, 0.0).unwrap().to_bezpath();
    let gradient =
        GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let raster = ContourRaster::new(&gradient, &region, false, 1.0, false, &Color::to_rgb)
        .expect("the rectangular coverage fits the contour sampling budget")
        .expect("the stroke paints a region");
    assert!(raster.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[0] > 0 && pixel[3] > 0), "the ramp contributes beyond the first stop");
    assert!(region.contains(Point::new(1025.0, 0.0)));
}
