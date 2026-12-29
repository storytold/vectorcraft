//! Read-only correspondence between a regular glyph and one of its prepared weight masters.

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Politeness, Show as _, announce};
use craft::ui::display::Text;
use craft::ui::runtime::env::Env;
use craft::ui::style::StyleCx;
use craft::ui::text::TextField;
use craft_geom::{BezPath, PathEl, Point, Rect};
use egui::Stroke;
use vectorcraft_engine::font_export::MasterCompatibility;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PointKind {
    Start,
    LineEnd,
    QuadControl,
    QuadEnd,
    CubicFirst,
    CubicSecond,
    CubicEnd,
}

impl PointKind {
    fn label(self) -> &'static str {
        match self {
            Self::Start => tl_later!("Contour start"),
            Self::LineEnd => tl_later!("Line endpoint"),
            Self::QuadControl => tl_later!("Quadratic control"),
            Self::QuadEnd => tl_later!("Quadratic endpoint"),
            Self::CubicFirst => tl_later!("First cubic control"),
            Self::CubicSecond => tl_later!("Second cubic control"),
            Self::CubicEnd => tl_later!("Cubic endpoint"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PointKey {
    contour: usize,
    element: usize,
    kind: PointKind,
}

#[derive(Clone, Copy, Debug)]
struct ViewPoint {
    key: PointKey,
    position: Point,
}

#[derive(Clone, Debug, Default)]
struct Drawing {
    contours: Vec<Vec<Point>>,
    points: Vec<ViewPoint>,
}

impl Drawing {
    fn new(path: Option<&BezPath>, tolerance: f64) -> Self {
        let Some(path) = path else { return Self::default() };
        let mut drawing = Self::default();
        craft_geom::flatten(path.iter(), tolerance, |element| match element {
            PathEl::MoveTo(p) => drawing.contours.push(vec![p]),
            PathEl::LineTo(p) => {
                if let Some(contour) = drawing.contours.last_mut() {
                    contour.push(p);
                }
            }
            PathEl::ClosePath => {
                if let Some(contour) = drawing.contours.last_mut()
                    && let Some(&first) = contour.first()
                    && contour.last() != Some(&first)
                {
                    contour.push(first);
                }
            }
            _ => {}
        });
        let mut contour = 0;
        let mut element = 0;
        let mut started = false;
        for command in path.iter() {
            if matches!(command, PathEl::MoveTo(_)) {
                if started {
                    contour += 1;
                }
                started = true;
                element = 0;
            } else {
                element += 1;
            }
            let mut point = |kind, position| drawing.points.push(ViewPoint { key: PointKey { contour, element, kind }, position });
            match command {
                PathEl::MoveTo(p) => point(PointKind::Start, p),
                PathEl::LineTo(p) => point(PointKind::LineEnd, p),
                PathEl::QuadTo(control, end) => {
                    point(PointKind::QuadControl, control);
                    point(PointKind::QuadEnd, end);
                }
                PathEl::CurveTo(first, second, end) => {
                    point(PointKind::CubicFirst, first);
                    point(PointKind::CubicSecond, second);
                    point(PointKind::CubicEnd, end);
                }
                PathEl::ClosePath => {}
            }
        }
        drawing
    }

    fn point(&self, key: PointKey) -> Option<Point> {
        // The contour and element indices increase during traversal, with each element's
        // control points emitted before its endpoint in PointKind order.
        self.points.binary_search_by_key(&key, |point| point.key).ok().map(|index| self.points[index].position)
    }
}

#[derive(Clone, Debug)]
struct PreparedView {
    report: MasterCompatibility,
    bounds: Rect,
    drawings: [Drawing; 2],
    keys: Vec<PointKey>,
}

impl PreparedView {
    fn new(report: MasterCompatibility) -> Self {
        let outlines = [report.regular.outline.as_ref(), report.comparison.outline.as_ref()];
        // The displayed handles can lie beyond the curve's tight bounds.
        let bounds = outlines.iter().flatten().fold(Rect::ZERO, |bounds, path| bounds.union(path.control_box()));
        // Both drawings use the same approximation in font units and the same screen scale.
        let tolerance = (bounds.width().max(bounds.height()) / 500.).max(0.1);
        let drawings = outlines.map(|outline| Drawing::new(outline, tolerance));
        let mut keys: Vec<_> = drawings[0].points.iter().map(|point| point.key).collect();
        for point in &drawings[1].points {
            if drawings[0].point(point.key).is_none() {
                keys.push(point.key);
            }
        }
        Self { report, bounds, drawings, keys }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct State {
    pub(super) character: String,
    pub(super) source: Option<char>,
    view: Option<(u64, PreparedView)>,
    selected: Option<PointKey>,
    announced: Option<PointKey>,
}

impl State {
    pub(super) fn clear(&mut self) {
        self.view = None;
        self.selected = None;
        self.announced = None;
    }

    pub(super) fn invalidate(&mut self, revision: u64) {
        if self.view.as_ref().is_some_and(|(read, _)| *read != revision) {
            self.clear();
        }
    }

    pub(super) fn set(&mut self, revision: u64, report: MasterCompatibility) {
        let view = PreparedView::new(report);
        self.selected = view.keys.first().copied();
        self.announced = None;
        self.view = Some((revision, view));
    }

    /// Returns whether a new pair is requested and an optional artboard to open.
    pub(super) fn show(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Lang) -> (bool, Option<usize>) {
        let tr = |text| crate::i18n::tr(lang, text);
        Text::new(tr("Master Compatibility")).show(ui);
        let old = self.character.clone();
        let mut inspect = false;
        ui.horizontal_wrapped(|ui| {
            TextField::new(tr("Regular glyph"), Bind::bound(&mut self.character)).show(ui);
            inspect = Button::new(tr("Compare masters")).show(ui).clicked();
        });
        if self.character != old {
            self.clear();
            self.source = None;
        }
        let Some((_, view)) = &self.view else { return (inspect, None) };
        let mut choose = None;
        ui.horizontal_wrapped(|ui| {
            Text::new(tr("Compare with")).show(ui);
            for &source in &view.report.sources {
                if super::glyph_button(ui, source, tr("Compare masters"), source != view.report.comparison.character).clicked() {
                    choose = Some(source);
                }
            }
        });
        let mut jump = None;
        for (label, outline) in [(tl_later!("Regular"), &view.report.regular), (tl_later!("Master"), &view.report.comparison)] {
            ui.horizontal_wrapped(|ui| {
                Text::new(tr(label)).show(ui);
                if super::glyph_button(ui, outline.character, tr("Go to glyph artboard"), outline.index.is_some()).clicked() {
                    jump = outline.index;
                }
                if outline.outline.is_none() {
                    Text::new(tr("Outline unavailable")).show(ui);
                }
            });
        }
        Text::new(tr("Select a point to show its correspondence.")).show(ui);
        let surface = paint_view(ui, view, &mut self.selected);
        if !view.keys.is_empty() {
            let index = self.selected.and_then(|key| view.keys.iter().position(|candidate| *candidate == key)).unwrap_or(0);
            ui.horizontal_wrapped(|ui| {
                if Button::new(tr("Previous point")).show(ui).clicked() {
                    self.selected = view.keys.get(index.checked_sub(1).unwrap_or(view.keys.len() - 1)).copied();
                }
                if Button::new(tr("Next point")).show(ui).clicked() {
                    self.selected = view.keys.get((index + 1) % view.keys.len()).copied();
                }
            });
        }
        let description = self.selected.map_or_else(|| tr("No points available.").to_owned(), |key| point_description(view, key, lang));
        Text::new(description.clone()).show(ui);
        surface.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, tr("Master outline comparison")));
        ui.ctx().accesskit_node_builder(surface.id, |node| {
            node.set_role(egui::accesskit::Role::GraphicsObject);
            node.set_read_only();
            node.set_description(description.clone());
        });
        // A measuring pass drops announcements, so the pass that shows the view makes this one.
        if self.announced != self.selected && !craft::ui::runtime::measure::active(ui.ctx()) {
            announce(ui.ctx(), description, Politeness::Polite);
            self.announced = self.selected;
        }
        if let Some(character) = choose {
            self.source = Some(character);
            self.clear();
            inspect = true;
        }
        (inspect, jump)
    }
}

fn point_description(view: &PreparedView, key: PointKey, lang: crate::i18n::Lang) -> String {
    let tr = |text| crate::i18n::tr(lang, text);
    let correspondence = if view.drawings.iter().all(|drawing| drawing.point(key).is_some()) {
        tr("Matching point in both masters.")
    } else {
        tr("No matching point in the other master.")
    };
    format!("{} {} · {} {} · {}. {}", tr("Contour"), key.contour + 1, tr("Element"), key.element + 1, tr(key.kind.label()), correspondence)
}

fn paint_view(ui: &mut egui::Ui, view: &PreparedView, selected: &mut Option<PointKey>) -> egui::Response {
    let width = ui.available_width().clamp(1., 420.);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 180.), egui::Sense::click());
    let half = rect.width() * 0.5;
    let scale = (f64::from((half - 16.).max(1.)) / view.bounds.width().max(1.)).min(f64::from(rect.height() - 16.) / view.bounds.height().max(1.));
    let center = view.bounds.center();
    let position = |slot: usize, p: Point| {
        egui::pos2(rect.left() + half * (slot as f32 + 0.5) + ((p.x - center.x) * scale) as f32, rect.center().y - ((p.y - center.y) * scale) as f32)
    };
    if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let nearest = view
            .drawings
            .iter()
            .enumerate()
            .flat_map(|(slot, drawing)| drawing.points.iter().map(move |point| (point.key, position(slot, point.position).distance_sq(pointer))))
            .filter(|(_, distance)| *distance <= 64.)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((key, _)) = nearest {
            *selected = Some(key);
        }
    }
    let painter = ui.painter_at(rect);
    let env = Env::of(ui);
    let style = StyleCx::of_env(ui.ctx(), &env);
    let color = &env.tokens.color;
    let ink = style.color(color.text.normal).egui();
    let accent = style.color(color.accent.indicator).egui();
    let unmatched = style.color(color.status.bad.text).egui();
    let connector = Stroke::new(1., style.color(color.text.muted).egui());
    for point in view.drawings[0].points.iter().filter(|point| point.key.kind == PointKind::Start) {
        if let Some(other) = view.drawings[1].point(point.key) {
            painter.line_segment([position(0, point.position), position(1, other)], connector);
        }
    }
    if let Some(key) = selected
        && let (Some(a), Some(b)) = (view.drawings[0].point(*key), view.drawings[1].point(*key))
    {
        painter.line_segment([position(0, a), position(1, b)], Stroke::new(1.5, accent));
    }
    for (slot, drawing) in view.drawings.iter().enumerate() {
        for (index, contour) in drawing.contours.iter().enumerate() {
            let color = if index % 2 == 0 { ink } else { accent };
            if contour.len() >= 2 {
                painter.add(egui::Shape::line(contour.iter().map(|&p| position(slot, p)).collect(), Stroke::new(1., color)));
            }
        }
        for point in &drawing.points {
            let at = position(slot, point.position);
            let active = *selected == Some(point.key);
            let color = if !active {
                ink
            } else if view.drawings[1 - slot].point(point.key).is_some() {
                accent
            } else {
                unmatched
            };
            if active || point.key.kind == PointKind::Start {
                painter.circle_filled(at, if active { 4. } else { 3. }, color);
            } else {
                painter.circle_stroke(at, 2., Stroke::new(0.7, color.gamma_multiply(0.65)));
            }
            if point.key.kind == PointKind::Start {
                painter.text(
                    at + egui::vec2(4., -4.),
                    egui::Align2::LEFT_BOTTOM,
                    (point.key.contour + 1).to_string(),
                    egui::FontId::proportional(10.),
                    color,
                );
            }
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_bounds_include_control_points_beyond_the_curves() {
        use vectorcraft_engine::font_export::MasterOutline;

        let mut regular = BezPath::new();
        regular.move_to((0., 0.));
        regular.curve_to((0., 1000.), (100., 1000.), (100., 0.));
        regular.close_path();
        let report = MasterCompatibility {
            base: 'A',
            sources: vec!['B'],
            regular: MasterOutline { character: 'A', index: Some(0), outline: Some(regular.clone()) },
            comparison: MasterOutline { character: 'B', index: Some(1), outline: Some(regular) },
        };
        let view = PreparedView::new(report);
        assert_eq!(view.bounds.y1, 1000.);
        let expected = [
            (PointKey { contour: 0, element: 0, kind: PointKind::Start }, Point::new(0., 0.)),
            (PointKey { contour: 0, element: 1, kind: PointKind::CubicFirst }, Point::new(0., 1000.)),
            (PointKey { contour: 0, element: 1, kind: PointKind::CubicSecond }, Point::new(100., 1000.)),
            (PointKey { contour: 0, element: 1, kind: PointKind::CubicEnd }, Point::new(100., 0.)),
        ];
        for drawing in &view.drawings {
            assert_eq!(drawing.points.len(), 4);
            for (point, (key, position)) in drawing.points.iter().zip(expected) {
                assert_eq!(point.key, key);
                assert_eq!(point.position, position);
            }
            assert!(drawing.points.iter().all(|point| point.position.y >= view.bounds.y0 && point.position.y <= view.bounds.y1));
        }
    }

    #[test]
    fn correspondence_preserves_contour_order_element_and_point_kind() {
        let mut regular = BezPath::new();
        regular.move_to((10., 20.));
        regular.curve_to((20., 30.), (30., 40.), (40., 50.));
        regular.line_to((50., 60.));
        regular.close_path();
        regular.move_to((60., 70.));
        regular.line_to((70., 80.));
        regular.close_path();
        let mut master = BezPath::new();
        master.move_to((15., 25.));
        master.line_to((45., 55.));
        master.line_to((55., 65.));
        master.close_path();
        let first = Drawing::new(Some(&regular), 0.1);
        let other = Drawing::new(Some(&master), 0.1);
        let first_start = PointKey { contour: 0, element: 0, kind: PointKind::Start };
        let handle = PointKey { contour: 0, element: 1, kind: PointKind::CubicFirst };
        let line = PointKey { contour: 0, element: 2, kind: PointKind::LineEnd };
        let second_start = PointKey { contour: 1, element: 0, kind: PointKind::Start };
        assert_eq!(first.point(first_start), Some(Point::new(10., 20.)));
        assert_eq!(other.point(first_start), Some(Point::new(15., 25.)));
        assert_eq!(first.point(handle), Some(Point::new(20., 30.)));
        assert!(other.point(handle).is_none(), "a straight segment has no cubic control point");
        assert_eq!(other.point(line), Some(Point::new(55., 65.)));
        assert!(other.point(second_start).is_none(), "missing contours have no invented correspondence");
        assert_eq!(first.contours.len(), 2);
        assert_eq!(other.contours.len(), 1);
    }
}
