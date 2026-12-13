use craft_geom::{Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::connector::{Binding, Port, Route};
use vectorcraft_doc::hit::enclosure_candidates;

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

pub const ID: &str = "smartConnector";

#[derive(Clone, Copy)]
struct End {
    at: Point,
    direction: Vec2,
    binding: Option<Binding>,
}

impl End {
    fn params(self) -> Value {
        self.binding.map_or_else(|| json!([self.at.x, self.at.y]), |b| json!(b))
    }
}

#[derive(Default)]
pub(crate) struct ConnectorTool {
    start: Option<End>,
    cursor: Option<End>,
    route: Route,
    arrow: bool,
}

impl ConnectorTool {
    fn snap(cx: &ToolContext, at: Point) -> End {
        let radius = cx.tol(11.0);
        let nearby = Rect::from_points(at, at).inflate(radius, radius);
        let boxes = cx.doc.symbol_boxes();
        let ids = enclosure_candidates(cx.doc, nearby, cx.isolation, cx.outline, true);
        ids.into_iter()
            .rev()
            .flat_map(|object| Port::ALL.map(|port| Binding { object, port }))
            .filter_map(|binding| {
                let (port, direction) = binding.resolve(cx.doc, &boxes)?;
                (port.distance(at) <= radius).then_some(End { at: port, direction, binding: Some(binding) })
            })
            .min_by(|a, b| a.at.distance(at).total_cmp(&b.at.distance(at)))
            .unwrap_or(End { at, direction: Vec2::ZERO, binding: None })
    }
}

impl Tool for ConnectorTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn options(&self) -> Value {
        json!({"route":self.route,"arrow":self.arrow})
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        match (key, value) {
            ("route", Value::String(s)) if matches!(s.as_str(), "straight" | "curved" | "elbow") => Ok(()),
            ("route", _) => Err("Route must be straight, curved, or elbow".into()),
            ("arrow", Value::Bool(_)) => Ok(()),
            ("arrow", _) => Err("Arrow must be on or off".into()),
            _ => Err(format!("Unknown Smart Connector option `{key}`")),
        }
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "route" => {
                if let Ok(route) = serde_json::from_value(value.clone()) {
                    self.route = route;
                }
            }
            "arrow" => {
                if let Some(arrow) = value.as_bool() {
                    self.arrow = arrow;
                }
            }
            _ => {}
        }
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if !ev.pos.is_finite() {
            self.start = None;
            self.cursor = None;
            return vec![];
        }
        let end = Self::snap(cx, ev.pos);
        self.cursor = Some(end);
        match ev.kind {
            PointerKind::Down => self.start = Some(end),
            PointerKind::Up => {
                if let Some(start) = self.start.take().filter(|start| start.at.distance(end.at) >= cx.tol(2.0)) {
                    return vec![Action::Exec(
                        "connector.create".into(),
                        json!({"start":start.params(),"end":end.params(),"route":self.route,"arrow":self.arrow}),
                    )];
                }
            }
            _ => {}
        }
        vec![]
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            self.start = None;
            self.cursor = None;
        }
        vec![]
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        self.busy() && key == ToolKey::Escape
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.start = None;
        self.cursor = None;
        vec![]
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(end) = self.cursor else { return vec![] };
        let color = cx.smart_guide_color;
        let mut overlays = Vec::new();
        if let Some(start) = self.start {
            let path = self.route.path(start.at, end.at, start.direction, end.direction).to_bezpath();
            overlays.push(Overlay::Path { path, color, width: 1.0, dashed: false });
        }
        for point in [self.start, Some(end)].into_iter().flatten().filter(|p| p.binding.is_some()) {
            overlays.push(Overlay::CurvePoint { p: point.at, color, filled: true, size: 5.0 });
        }
        overlays
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cx, doc_with_live_rect, paint};
    use vectorcraft_doc::Selection;

    #[test]
    fn unpainted_rectangle_center_can_start_a_bound_connector() {
        let (doc, object) = doc_with_live_rect();
        let selection = Selection::default();
        let paint = paint();
        for outline in [false, true] {
            let cx = ToolContext { outline, ..cx(&doc, &selection, &paint) };
            let mut tool = ConnectorTool::default();
            tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
            let done = tool.pointer(&cx, &PointerEvent::new(PointerKind::Up, 240.0, 240.0));
            assert_eq!(done, vec![Action::Exec("connector.create".into(), json!({
                "start": Binding { object, port: Port::Center },
                "end": [240.0, 240.0],
                "route": Route::Straight,
                "arrow": false,
            }))], "the hollow center binds in both views");
        }
    }
}
