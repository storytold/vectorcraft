use std::sync::Arc;

use craft_geom::{PathData, Point};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, Symbol};

pub(crate) use vectorcraft_engine::cmd::arrowheads::*;

mod tests {
    use super::*;
    use craft_geom::{BezPath, kurbo};
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    /// A live Outline Stroke effect in arrowhead art always keeps its inner lobe.
    #[test]
    fn arrowhead_effects_keep_lobes_under_both_settings() {
        let center = Point::new(150.0, 150.0);
        let mut arc = BezPath::new();
        arc.move_to(center + (30.0, 0.0));
        kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
        let mut doc = Document::new(300.0, 300.0);
        let mut art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.outlineStroke".into(), params: json!({"width": 150.0}), visible: true });
        doc.symbols.push(Symbol { name: "Arc".into(), art: Arc::new(art), dynamic: false });

        let off = with_trim_inner_lobes(false, || heads_of(&doc));
        let on = with_trim_inner_lobes(true, || heads_of(&doc));
        assert_eq!(off.heads.len(), 1, "{:?}", off.skipped);
        assert_eq!(on.heads, off.heads);
    }
}
