//! Whether the art of a soft mask covers what is drawn through it. A gradient drawn through the same
//! gradient in grays is how a gradient with transparent stops is written, but only where the mask
//! has all of the object: a mask of another shape hides part of it, and stays an opacity mask.
//! Shapes that are not plainly covered count as not covered, so the mask stays and draws as the file
//! says.

use kurbo::Point;

use super::device::{BOX_ROUNDING, PAGE_ROUNDING, covers_page};
use super::state::stroke_outline;
use super::{
    Affine, AppearanceItem, BezPath, FillRule, LineCap, LineJoin, Node, NodeKind, PathEl, Rect, Shape, StrokeLayer, StrokeProps, closed_subpaths,
    is_rectangle,
};

/// How far art may reach past a shape that covers it, in points: a file rounds the numbers of the
/// box that bounds a mask. Less for thinner art.
const ROUNDING: f64 = 0.1;
/// The part of the art's lesser side it may reach past.
const ROUNDING_PART: f64 = 0.05;

/// Does the mask art `mask`, one painted path in groups and clip groups, paint all of what path
/// `art` paints under the clipping paths `clips`? The mask's path and each clip round it has to be a
/// rectangle, in any turn, that holds the art, or have the shape of the art or of a clip on it. What
/// paints as far as it can, as `sh` does, comes in as a rectangle that ends at `page`, or in a `.ai`
/// at one of the page's `boxes` round `page`, whose clip isn't kept. So a side on one of those is
/// taken to go on.
pub(super) fn covers<'a>(mask: &Node, art: &Node, clips: impl Iterator<Item = &'a Node>, page: Rect, boxes: &[Rect]) -> bool {
    let (NodeKind::Path { path, rule, .. }, [item]) = (&art.kind, art.appearance.items.as_slice()) else { return false };
    let path = path.to_bezpath();
    let (own, stroke) = match item {
        AppearanceItem::Fill(_) => (Some((path.clone(), Some(*rule))), None),
        AppearanceItem::Stroke(st) => (stroked(&path, st).map(|outline| (outline, None)), Some(st)),
    };
    let Some(own) = own else { return false };
    let size = own.0.bounding_box().size();
    let rounding = ROUNDING.min(ROUNDING_PART * size.width.min(size.height));
    let clips = clips.filter_map(|n| match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.to_bezpath(), Some(*rule))),
        _ => None,
    });
    Art { path, stroke, within: std::iter::once(own).chain(clips).collect(), page, boxes, rounding }.inside(mask)
}

/// A path that fills or strokes (`stroke`) `path`.
struct Art<'a> {
    path: BezPath,
    stroke: Option<&'a StrokeLayer>,
    /// The areas it paints within: its own and those of the clips on it, with their fill rules (a
    /// stroke's outline has none).
    within: Vec<(BezPath, Option<FillRule>)>,
    page: Rect,
    boxes: &'a [Rect],
    /// How far it may reach past a shape that covers it.
    rounding: f64,
}

impl Art<'_> {
    fn inside(&self, mask: &Node) -> bool {
        // An opacity mask of its own hides some of the mask's art.
        if mask.extras().mask.is_some() {
            return false;
        }
        match &mask.kind {
            NodeKind::Group { children, .. } => children.iter().all(|c| self.inside(c)),
            NodeKind::Path { path, rule, clipping, .. } => {
                let shape = path.to_bezpath();
                match mask.appearance.items.as_slice() {
                    [AppearanceItem::Stroke(st)] if !clipping => {
                        self.stroke.is_some_and(|own| same_stroke(own, st)) && same_path(&self.path, &shape, self.rounding)
                    }
                    _ => self.in_rectangle(&shape) || self.has_shape(&shape, *rule),
                }
            }
            _ => false,
        }
    }

    /// Is `shape` that of the art or of a clip on it?
    fn has_shape(&self, shape: &BezPath, rule: FillRule) -> bool {
        let shape = closed_subpaths(shape);
        self.within.iter().any(|(area, r)| *r == Some(rule) && same_path(&closed_subpaths(area), &shape, self.rounding))
    }

    /// Is `shape` one rectangle or parallelogram that holds the art, or goes on where it doesn't
    /// ([`Self::within_open_sides`])?
    fn in_rectangle(&self, shape: &BezPath) -> bool {
        let Some((corner, [u, v])) = parallelogram(shape, (self.rounding / 10.0).max(1e-6)) else { return false };
        let area = u.cross(v).abs();
        if !area.is_finite() || area < 1e-9 {
            return false;
        }
        // In the space where `shape` is the unit square.
        let to_unit = Affine::new([u.x, u.y, v.x, v.y, corner.x, corner.y]).inverse();
        let boxes = self.within.iter().map(|(area, _)| (to_unit * area.clone()).bounding_box());
        let Some(b) = boxes.reduce(|a, b| Rect::new(a.x0.max(b.x0), a.y0.max(b.y0), a.x1.min(b.x1), a.y1.min(b.y1))) else { return false };
        let (dx, dy) = (self.rounding * v.hypot() / area, self.rounding * u.hypot() / area);
        if b.x0 >= -dx && b.x1 <= 1.0 + dx && b.y0 >= -dy && b.y1 <= 1.0 + dy {
            return true;
        }
        self.within_open_sides(shape)
    }

    /// Is `shape` an upright rectangle that holds the art but for what lies past sides of it that are
    /// on the page's own, or on those of one of its boxes, where the mask goes on?
    fn within_open_sides(&self, shape: &BezPath) -> bool {
        // A pattern's cell, which has no page, isn't in the space of the boxes.
        if !is_rectangle(shape) || self.page.area() <= 0.0 {
            return false;
        }
        let sides = |r: Rect| [-r.x0, -r.y0, r.x1, r.y1];
        let (mask, page) = (sides(shape.bounding_box()), sides(self.page));
        // The clips left out: those to a box, within its rounding, that cover the page. A clip to a
        // box inside the page ends the mask there.
        let left_out = |b: &&Rect| covers_page(&b.inflate(BOX_ROUNDING, BOX_ROUNDING).to_path(0.1), self.page);
        let boxes: Vec<_> = self.boxes.iter().filter(left_out).map(|b| sides(*b)).collect();
        (0..4).all(|i| {
            let reaches = self.within.iter().map(|(area, _)| sides(area.bounding_box())[i]).fold(f64::INFINITY, f64::min);
            let on_box = || mask[i] >= page[i] - PAGE_ROUNDING && boxes.iter().any(|b| (b[i] - mask[i]).abs() <= BOX_ROUNDING);
            reaches <= mask[i] + self.rounding || (page[i] - mask[i]).abs() <= self.rounding || on_box()
        })
    }
}

/// The first corner and the two sides from it of `path`, when that is one parallelogram, within `tol`.
fn parallelogram(path: &BezPath, tol: f64) -> Option<(Point, [kurbo::Vec2; 2])> {
    let mut pts: Vec<Point> = Vec::with_capacity(5);
    for (i, el) in path.elements().iter().enumerate() {
        match *el {
            PathEl::MoveTo(p) if i == 0 => pts.push(p),
            PathEl::LineTo(p) if pts.len() < 5 => pts.push(p),
            PathEl::ClosePath if i + 1 == path.elements().len() => {}
            _ => return None,
        }
    }
    if let [a, .., e] = pts.as_slice()
        && pts.len() == 5
        && a.distance(*e) < 1e-6
    {
        pts.pop();
    }
    let [a, b, c, d] = pts.as_slice() else { return None };
    ((*b - *a) - (*c - *d)).hypot().le(&tol).then_some((*a, [*b - *a, *d - *a]))
}

/// Do `a` and `b` have the same segments, within `rounding`?
fn same_path(a: &BezPath, b: &BezPath, rounding: f64) -> bool {
    let near = |p: &Point, q: &Point| p.distance(*q) <= rounding;
    a.elements().len() == b.elements().len()
        && a.elements().iter().zip(b.elements()).all(|(a, b)| match (a, b) {
            (PathEl::MoveTo(p), PathEl::MoveTo(q)) | (PathEl::LineTo(p), PathEl::LineTo(q)) => near(p, q),
            (PathEl::QuadTo(p1, p), PathEl::QuadTo(q1, q)) => near(p1, q1) && near(p, q),
            (PathEl::CurveTo(p1, p2, p), PathEl::CurveTo(q1, q2, q)) => near(p1, q1) && near(p2, q2) && near(p, q),
            (PathEl::ClosePath, PathEl::ClosePath) => true,
            _ => false,
        })
}

/// Do strokes `a` and `b` paint the same area of a path?
fn same_stroke(a: &StrokeLayer, b: &StrokeLayer) -> bool {
    (a.width - b.width).abs() < 1e-3 && a.cap == b.cap && a.join == b.join && a.miter_limit == b.miter_limit && a.dash == b.dash
}

/// The area that the stroke `st` of `path` paints within: that of the stroke without its dashes, as
/// the PDF export takes it for the box of a mask.
pub(super) fn stroked(path: &BezPath, st: &StrokeLayer) -> Option<BezPath> {
    let props = StrokeProps {
        line_width: st.width as f32,
        line_cap: match st.cap {
            LineCap::Butt => kurbo::Cap::Butt,
            LineCap::Round => kurbo::Cap::Round,
            LineCap::Square => kurbo::Cap::Square,
        },
        line_join: match st.join {
            LineJoin::Miter => kurbo::Join::Miter,
            LineJoin::Round => kurbo::Join::Round,
            LineJoin::Bevel => kurbo::Join::Bevel,
        },
        miter_limit: st.miter_limit as f32,
        ..Default::default()
    };
    stroke_outline(path, Affine::IDENTITY, &props, true)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Dash, Document, Node};
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

    use super::{Affine, BezPath, LineCap, Rect, Shape};
    use crate::tests::import_fidelity::stream;
    use crate::*;

    /// Each object of `d` with a gradient: whether it has an opacity mask, and whether a stop of its
    /// gradient is translucent.
    fn gradients(d: &Document) -> Vec<(bool, bool)> {
        let mut out = vec![];
        d.walk(|n| {
            if let [item] = n.appearance.items.as_slice()
                && let Paint::Gradient(g) = item.paint()
            {
                out.push((n.extras().mask.is_some(), g.gradient.stops.iter().any(|s| s.opacity < 0.99)));
            }
        });
        out
    }

    /// `art` painted with the gradient `/A`, drawn through a soft mask that draws `mask` with the
    /// same gradient in grays, `/G`.
    fn through(art: &str, mask: &str) -> Document {
        on_page(PdfPage::new(100.0, 100.0, &format!("/S gs {art}")), mask, &ImportOptions::default())
    }

    /// `page` with those resources, and `mask` as the art of the soft mask `/S`.
    fn on_page(page: PdfPage, mask: &str, options: &ImportOptions) -> Document {
        let shading = |space: &str, from: &str, to: &str| {
            format!(
                "<< /ShadingType 2 /ColorSpace /{space} /Coords [10 0 90 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [{from}] /C1 [{to}] /N 1 >> >>"
            )
        };
        let (color, gray) = (shading("DeviceRGB", "1 0 0", "0 0 1"), shading("DeviceGray", "1", "0.2"));
        let group = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [-60 -60 160 160] /Group << /S /Transparency /CS /DeviceGray >> \
                 /Resources << /Shading << /G {gray} >> /Pattern << /G << /PatternType 2 /Shading {gray} >> >> >>"
            ),
            mask,
        );
        let resources = format!(
            "/Shading << /A {color} >> /Pattern << /A << /PatternType 2 /Shading {color} >> >> /ExtGState << /S << /SMask << /Type /Mask /S /Luminosity /G {} 0 R >> >> >>",
            first_extra(1)
        );
        import_with_report(&pdf_with(&[PdfPage { resources, ..page }], &[&group], None), options).unwrap().document
    }

    const SQUARE: &str = "/Pattern cs /A scn 20 20 60 60 re f";
    const DIAMOND: &str = "50 20 m 80 50 l 50 80 l 20 50 l h";
    const LEAF: &str = "20 50 m 40 80 60 80 80 50 c 60 20 40 20 20 50 c h";

    #[test]
    fn a_gradient_takes_the_opacity_of_a_soft_mask_that_covers_it() {
        let gray = "/Pattern cs /G scn";
        let leaf = format!("/Pattern cs /A scn {LEAF} f");
        let stroke = "20 w 30 30 40 40 re S";
        for (art, mask) in [
            (SQUARE, "/G sh".to_string()),
            (SQUARE, "20 20 60 60 re W n /G sh".into()),
            (SQUARE, format!("{gray} 20 20 60 60 re f")),
            // A clip with a turned side, and a box the file rounded.
            (&*leaf, "50 -10 m 110 50 l 50 110 l -10 50 l h W n /G sh".into()),
            (SQUARE, "20.05 20 59.9 60 re W n /G sh".into()),
            (&*leaf, format!("{LEAF} W n /G sh")),
            (&*leaf, format!("{gray} {LEAF} f")),
            // `sh` paints past the page too.
            ("/Pattern cs /A scn -50 20 200 60 re f", "/G sh".into()),
            ("/Pattern cs /A scn -50 20 200 60 re f", "-5 -5 110 110 re W n /G sh".into()),
            // A shape written as a clip on `sh`, through its box, and through the same clip.
            (&*format!("{LEAF} W n /A sh"), "20 25 60 50 re W n /G sh".into()),
            (&*format!("{LEAF} W n /A sh"), format!("{LEAF} W n /G sh")),
            (&*format!("/Pattern CS /A SCN {stroke}"), "20 20 60 60 re W n /G sh".into()),
            (&*format!("/Pattern CS /A SCN {stroke}"), format!("/Pattern CS /G SCN {stroke}")),
        ] {
            assert_eq!(gradients(&through(art, &mask)), [(false, true)], "{art} through {mask}");
        }
    }

    #[test]
    fn a_soft_mask_that_does_not_cover_the_gradient_it_masks_keeps_its_shape() {
        let gray = "/Pattern cs /G scn";
        let stroke = "/Pattern CS /A SCN 20 w 30 30 40 40 re S";
        for (art, mask) in [
            (SQUARE, format!("{gray} 30 40 40 20 re f")),
            (SQUARE, "30 40 40 20 re W n /G sh".to_string()),
            // As wide and high as the square, but not all of it.
            (SQUARE, format!("{gray} {DIAMOND} f")),
            (SQUARE, format!("{DIAMOND} W n /G sh")),
            (SQUARE, format!("{gray} {LEAF} f")),
            (SQUARE, format!("{gray} 10 10 80 80 re 40 40 20 20 re f*")),
            (SQUARE, "/Pattern CS /G SCN 20 w 30 30 40 40 re S".into()),
            (&*format!("{LEAF} W n /A sh"), format!("{gray} {DIAMOND} f")),
            // A thin bar, and a mask within a hair's breadth of it.
            ("/Pattern cs /A scn 20 50 60 0.2 re f", "/Pattern cs /G scn 20 50.05 60 0.05 re f".into()),
            // The stroke paints past its path.
            (stroke, format!("{gray} 30 30 40 40 re f")),
            (stroke, "/Pattern CS /G SCN 10 w 30 30 40 40 re S".into()),
        ] {
            assert_eq!(gradients(&through(art, &mask)), [(true, false)], "{art} through {mask}");
        }
    }

    /// A `.ai` clips its art to a box of the page, and shows what reaches past it. `sh` in the mask ends
    /// there too.
    #[test]
    fn a_gradient_past_the_boxes_of_an_ai_page_takes_the_opacity_of_its_mask() {
        let open = |crop: CropTo, clip: &str, mask: &str| {
            let page = PdfPage {
                media: [-20.0, -20.0, 120.0, 120.0],
                bleed: Some([-9.0, -9.0, 109.0, 109.0]),
                trim: Some([0.0, 0.0, 100.0, 100.0]),
                entries: "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into(),
                ..PdfPage::new(100.0, 100.0, &format!("{clip} re W n /S gs /Pattern cs /A scn -50 20 200 60 re f"))
            };
            on_page(page, mask, &ImportOptions { crop, ..Default::default() })
        };
        for clip in ["-9 -9 118 118", "-20 -20 140 140", "-9.4 -9.4 118.8 118.8"] {
            let d = open(CropTo::Trim, clip, &format!("{clip} re W n /G sh"));
            assert_eq!(gradients(&d), [(false, true)], "{clip}");
            assert!(d.art_bounds().unwrap().x1 > 140.0, "it opens whole: {clip}");
        }
        // Between the boxes, or short of one on one side, the mask ends there.
        for mask in ["-5 -5 110 110 re W n /G sh", "-9 -9 100 118 re W n /G sh"] {
            assert_eq!(gradients(&open(CropTo::Trim, "-9 -9 118 118", mask)), [(true, false)], "{mask}");
        }
        // With the media box as the artboard, a clip to a smaller box ends the mask.
        for mask in ["0 0 100 100 re W n /G sh", "-9 -9 118 118 re W n /G sh"] {
            assert_eq!(gradients(&open(CropTo::Media, "-20 -20 140 140", mask)), [(true, false)], "{mask}");
        }
    }

    /// The PDF export bounds the mask of transparent stops by the box of the shape or of its stroke, in
    /// the object's own space.
    #[test]
    fn exported_gradients_with_transparent_stops_come_back_without_masks() {
        let mut stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        stops[1].opacity = 0.2;
        let faded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let turned = |s: &dyn Fn() -> BezPath| Affine::rotate_about(0.6, kurbo::Point::new(50.0, 50.0)) * s();
        let oval = || kurbo::Ellipse::new((50.0, 50.0), (30.0, 12.0), 0.0).to_path(0.01);
        let corner = || BezPath::from_svg("M20 70 L50 20 L80 70").unwrap();
        let wide = || Rect::new(-60.0, 30.0, 180.0, 60.0).to_path(0.1);
        let filled = || Appearance::basic(faded.clone(), Paint::None, 0.0);
        let stroked = |cap: LineCap, dash: Option<Dash>| {
            let mut a = Appearance::basic(Paint::None, faded.clone(), 9.0);
            let st = a.stroke_mut().unwrap();
            (st.cap, st.dash) = (cap, dash);
            a
        };
        let dash = Dash { pattern: vec![11.0, 7.0], offset: 0.0, align_corners: false };
        let art = [
            (turned(&oval), filled()),
            (wide(), filled()),
            (corner(), stroked(LineCap::Square, None)),
            (turned(&oval), stroked(LineCap::Butt, None)),
            (turned(&oval), stroked(LineCap::Square, Some(dash.clone()))),
            (turned(&corner), stroked(LineCap::Round, Some(dash))),
        ];
        for (path, look) in art {
            let mut d = Document::new(100.0, 100.0);
            let id = d.alloc_id();
            let node = Node::path(id, craft_geom::PathData::from_bezpath(&path), look);
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(node));
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            assert_eq!(gradients(&back), [(false, true)], "{}", path.to_svg());
        }
    }
}
