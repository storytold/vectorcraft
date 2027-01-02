//! Color Halftone's Max Radius was a distance in points until documents of version 3; since then
//! it is in pixels of the Document Raster Effects resolution, as public documentation gives it
//! (#3260). [`Document::migrate_halftone_radii`] converts the radii of older documents, and
//! [`Document::halftone_radii_to_points`] converts them back for a file saved for an older app.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::limits::FORMAT_VERSION;
use crate::random_transform::num;
use crate::style_libs::StyleLibrary;
use crate::{Appearance, Document, Effect, Node, NodeKind, RepeatKind};

/// The first document version whose Color Halftone radii are in pixels.
const PIXEL_RADII_SINCE: u32 = 3;
const HALFTONE: &str = "pixelate.colorHalftone";
const RADIUS: &str = "maxRadius";
/// The key of `Document::unknown` that holds the brush definitions (`vectorcraft-brush`'s
/// `DOC_KEY`), whose art can carry effects.
pub(crate) const BRUSHES: &str = "brushes";
/// The radius (points) an older document's halftone without one drew with.
const OLD_DEFAULT: f64 = 8.0;
/// The range the radius was kept within in points, and is kept within in pixels.
const RANGE: std::ops::RangeInclusive<f64> = 4.0..=127.0;

impl Document {
    /// Saved before version 3: each Color Halftone's Max Radius in points becomes the pixels of
    /// the document's raster effects resolution that draw the same dots, within the 4 to 127 px
    /// the effect takes (a radius over 127 px, from a large radius at a high resolution, draws
    /// smaller dots than before). In the art, symbols, patterns, graph designs, opacity masks and
    /// graphic styles.
    pub fn migrate_halftone_radii(&mut self) {
        if self.version >= PIXEL_RADII_SINCE {
            return;
        }
        self.version = FORMAT_VERSION;
        let k = self.raster_ppi() / 72.0;
        self.each_effect(HALFTONE, &mut |e| {
            rescale(e, k);
        });
    }

    /// For a file saved for an app before version 3 (every native file version before today's):
    /// each Color Halftone's Max Radius in pixels becomes the points that draw the same dots,
    /// within the 4 to 127 pt that app takes (a radius under 4 pt, from a fine screen at a high
    /// resolution, draws bigger dots there), and the document becomes version 2, so reopening the
    /// file here converts them back. Returns `true` when any radius, a hidden effect's too, is
    /// outside the 4 to 127 pt.
    pub fn halftone_radii_to_points(&mut self) -> bool {
        let mut limited = false;
        if self.version >= PIXEL_RADII_SINCE {
            self.version = PIXEL_RADII_SINCE - 1;
            let k = 72.0 / self.raster_ppi();
            self.each_effect(HALFTONE, &mut |e| limited |= rescale(e, k));
        }
        limited
    }

    /// `fix` each effect `id` in the art, symbols, patterns (and the one being edited as it was),
    /// graph designs, opacity masks, Shaper edits, graphic styles and brush definitions.
    pub(crate) fn each_effect(&mut self, id: &str, fix: &mut dyn FnMut(&mut Effect)) {
        for l in &mut self.layers {
            node(l, id, fix);
        }
        for s in &mut self.symbols {
            node(&mut s.art, id, fix);
        }
        // Pattern editing is saved with the pattern as it was, which Cancel puts back.
        for p in self.patterns.iter_mut().chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut())) {
            for a in &mut p.art {
                node(a, id, fix);
            }
        }
        for g in &mut self.graph_designs {
            node(&mut g.art, id, fix);
        }
        if self.graphic_styles.iter().any(|s| has_effect(&s.appearance, id)) {
            for s in self.graphic_styles.iter_mut() {
                appearance(&mut s.appearance, id, fix);
            }
        }
        if let Some(b) = self.unknown.get_mut(BRUSHES) {
            brushes(b, id, fix);
        }
    }

    /// Do the params of any effect `id` that [`Document::each_effect`] reaches pass `test`?
    pub(crate) fn any_effect(&self, id: &str, test: &dyn Fn(&Value) -> bool) -> bool {
        self.any_saved_object(&|n| object_any(n, id, test))
            || self.graphic_styles.iter().any(|s| appearance_any(&s.appearance, id, test))
            || self.unknown.get(BRUSHES).is_some_and(|b| brushes_any(b, id, test))
    }

    /// Does any object in the art, symbols, patterns (and the one being edited as it was), graph
    /// designs and their opacity masks pass `test`?
    pub(crate) fn any_saved_object(&self, test: &dyn Fn(&Node) -> bool) -> bool {
        self.saved_roots().any(|n| any_object(n, test))
    }

    /// The layers and the art of the symbols, patterns (and the one being edited as it was) and graph
    /// designs.
    pub(crate) fn saved_roots(&self) -> impl Iterator<Item = &Arc<Node>> {
        let patterns = self.patterns.iter().chain(self.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()));
        self.layers
            .iter()
            .chain(self.symbols.iter().map(|s| &s.art))
            .chain(patterns.flat_map(|p| p.art.iter()))
            .chain(self.graph_designs.iter().map(|g| &g.art))
    }
}

/// Does any object of `n`'s subtree, its opacity masks included, pass `test`?
pub(crate) fn any_object(n: &Node, test: &dyn Fn(&Node) -> bool) -> bool {
    test(n)
        || n.extras().mask.as_ref().is_some_and(|m| any_object(&m.art, test))
        || n.children().is_some_and(|ch| ch.iter().any(|c| any_object(c, test)))
}

/// `fix` each object of `n`'s subtree, its opacity masks included, that passes `test`. Only those
/// objects and the ones they are in are copied: a save shares the rest with the open document.
pub(crate) fn fix_objects(n: &mut Arc<Node>, test: &dyn Fn(&Node) -> bool, fix: &mut dyn FnMut(&mut Node)) {
    let mut found = HashSet::new();
    if find_objects(n, test, &mut found) {
        fix_found(n, &found, test, fix);
    }
}

/// Add the objects of `n`'s subtree that pass `test`, and the ones they are in, to `found`.
/// Returns `true` when there is any.
fn find_objects(n: &Arc<Node>, test: &dyn Fn(&Node) -> bool, found: &mut HashSet<*const Node>) -> bool {
    let mut any = test(n);
    for c in n.extras().mask.iter().map(|m| &m.art).chain(n.children().into_iter().flatten()) {
        any |= find_objects(c, test, found);
    }
    if any {
        found.insert(Arc::as_ptr(n));
    }
    any
}

fn fix_found(n: &mut Arc<Node>, found: &HashSet<*const Node>, test: &dyn Fn(&Node) -> bool, fix: &mut dyn FnMut(&mut Node)) {
    if !found.contains(&Arc::as_ptr(n)) {
        return;
    }
    let n = Arc::make_mut(n);
    if test(n) {
        fix(n);
    }
    if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()) {
        fix_found(&mut m.art, found, test, fix);
    }
    for c in n.children_mut().into_iter().flatten() {
        fix_found(c, found, test, fix);
    }
}

impl StyleLibrary {
    /// `fix` each effect `id` in the styles and in the art of the patterns and brushes.
    pub(crate) fn each_effect(&mut self, id: &str, fix: &mut dyn FnMut(&mut Effect)) {
        for s in &mut self.styles {
            appearance(&mut s.appearance, id, fix);
        }
        for a in self.patterns.iter_mut().flat_map(|p| &mut p.art) {
            node(a, id, fix);
        }
        for b in &mut self.brushes {
            brushes(b, id, fix);
        }
    }
}

/// `fix` each effect `id` in JSON `v` (brush definitions): every object whose `id` is that text is
/// a serialized [`Effect`] (object ids are numbers).
fn brushes(v: &mut Value, id: &str, fix: &mut dyn FnMut(&mut Effect)) {
    match v {
        Value::Object(m) if m.get("id").and_then(Value::as_str) == Some(id) => {
            let params = m.get("params").cloned().unwrap_or(Value::Null);
            let mut e = Effect { id: id.into(), params, visible: true };
            fix(&mut e);
            m.insert("params".into(), e.params);
        }
        Value::Object(m) => m.values_mut().for_each(|v| brushes(v, id, fix)),
        Value::Array(a) => a.iter_mut().for_each(|v| brushes(v, id, fix)),
        _ => {}
    }
}

/// Do the params of any effect `id` in JSON `v` (brush definitions) pass `test`?
fn brushes_any(v: &Value, id: &str, test: &dyn Fn(&Value) -> bool) -> bool {
    match v {
        Value::Object(m) if m.get("id").and_then(Value::as_str) == Some(id) => test(m.get("params").unwrap_or(&Value::Null)),
        Value::Object(m) => m.values().any(|v| brushes_any(v, id, test)),
        Value::Array(a) => a.iter().any(|v| brushes_any(v, id, test)),
        _ => false,
    }
}

/// `e`'s radius times `k` (pixels a point, or points a pixel), within the effect's range, when it
/// is a Color Halftone. Its default is 8 in either unit. `true` when the range changes the scaled
/// radius by more than rounding does (4 pt opened at 300 ppi is a hair off 4 pt again).
fn rescale(e: &mut Effect, k: f64) -> bool {
    if e.id != HALFTONE {
        return false;
    }
    let pt = num(&e.params, RADIUS, OLD_DEFAULT);
    let px = pt.clamp(*RANGE.start(), *RANGE.end()) * k;
    if !e.params.is_object() {
        e.params = Value::Object(Default::default());
    }
    let kept = px.clamp(*RANGE.start(), *RANGE.end());
    e.params[RADIUS] = json!(kept);
    (kept - px).abs() > 1e-9
}

fn appearance_any(a: &Appearance, id: &str, test: &dyn Fn(&Value) -> bool) -> bool {
    a.effects.iter().chain(a.items.iter().flat_map(|i| i.effects())).any(|e| e.id == id && test(&e.params))
}

fn has_effect(a: &Appearance, id: &str) -> bool {
    appearance_any(a, id, &|_| true)
}

/// Do the params of any effect `id` that [`node`] fixes on `n` itself pass `test`?
fn object_any(n: &Node, id: &str, test: &dyn Fn(&Value) -> bool) -> bool {
    let shaper = n.extras().shaper.as_deref();
    let mut edits = shaper.into_iter().flat_map(|s| {
        let faces = s.faces.iter().filter_map(|f| f.paint.as_ref());
        faces.chain(s.edges.iter().filter_map(|e| e.paint.as_ref()))
    });
    appearance_any(&n.appearance, id, test) || (id != HALFTONE && own_lists_any(n, id, test)) || edits.any(|p| appearance_any(p, id, test))
}

/// Do the params of any effect `id` of `n`'s type path, or in the list a Repeater keeps of its
/// boundary's effects, pass `test`?
fn own_lists_any(n: &Node, id: &str, test: &dyn Fn(&Value) -> bool) -> bool {
    match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref().is_some_and(|a| appearance_any(a, id, test)),
        NodeKind::Repeat(r) => match &r.kind {
            RepeatKind::Repeater(grid) => {
                grid.boundary_distortion.as_deref().is_some_and(|b| b.effects.iter().any(|e| e.id == id && test(&e.params)))
            }
            _ => false,
        },
        _ => false,
    }
}

fn appearance(a: &mut Appearance, id: &str, fix: &mut dyn FnMut(&mut Effect)) {
    for e in a.effects.iter_mut().chain(a.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut())).filter(|e| e.id == id) {
        fix(e);
    }
}

/// Fix the effects `id` of `n`'s subtree, its type paths' own fills and strokes, its Repeaters'
/// stored boundary effects, its opacity masks and its Shaper edits (copying only what changes).
/// A Color Halftone on a type path or in a Repeater's stored list keeps its radius: both hold it in
/// pixels in every document version, also in the version 2 documents that VectorCraft 0.26 and
/// 0.27 save for older apps.
fn node(n: &mut Arc<Node>, id: &str, fix: &mut dyn FnMut(&mut Effect)) {
    fix_objects(n, &|n| object_any(n, id, &|_| true), &mut |n| object(n, id, fix));
}

/// [`node`] for `n` itself, without its opacity mask and the objects in it.
fn object(n: &mut Node, id: &str, fix: &mut dyn FnMut(&mut Effect)) {
    if has_effect(&n.appearance, id) {
        appearance(&mut n.appearance, id, fix);
    }
    let own_lists = id != HALFTONE;
    if own_lists
        && let NodeKind::Text(t) = &mut n.kind
        && t.type_path_paint.as_deref().is_some_and(|a| has_effect(a, id))
        && let Some(a) = t.type_path_paint.as_deref_mut()
    {
        appearance(a, id, fix);
    }
    // A Repeater keeps its boundary's effects apart from the boundary's own.
    if own_lists
        && let NodeKind::Repeat(r) = &mut n.kind
        && let RepeatKind::Repeater(grid) = &mut r.kind
        && let Some(b) = grid.boundary_distortion.as_deref_mut()
    {
        b.effects.iter_mut().filter(|e| e.id == id).for_each(&mut *fix);
    }
    // A Shaper Group's face and edge edits paint with appearances of their own.
    if let Some(s) = n.extras_if_any().and_then(|x| x.shaper.as_mut()) {
        let faces = s.faces.iter_mut().filter_map(|f| f.paint.as_mut());
        for p in faces.chain(s.edges.iter_mut().filter_map(|e| e.paint.as_mut())) {
            appearance(p, id, fix);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn halftone(radius: Option<f64>) -> Effect {
        let params = radius.map_or_else(|| json!({"channel1": 108.0}), |r| json!({"maxRadius": r, "channel1": 108.0}));
        Effect { id: HALFTONE.into(), params, visible: true }
    }

    fn radius(e: &Effect) -> f64 {
        e.params[RADIUS].as_f64().unwrap()
    }

    #[test]
    fn older_radii_become_the_pixels_that_draw_the_same_dots() {
        for (ppi, pt, px) in [(72.0, 8.0, 8.0), (300.0, 8.0, 33.333333333333336), (300.0, 4.0, 16.666666666666668), (150.0, 127.0, 127.0)] {
            let mut e = halftone(Some(pt));
            rescale(&mut e, ppi / 72.0);
            assert!((radius(&e) - px).abs() < 1e-9, "{pt} pt at {ppi} ppi: {}", radius(&e));
            assert_eq!(e.params["channel1"], json!(108.0), "the angles stay");
        }
        // A radius left out drew at the old default, 8 pt.
        let mut e = halftone(None);
        rescale(&mut e, 300.0 / 72.0);
        assert!((radius(&e) - 33.333333333333336).abs() < 1e-9);
        // Text drew at the number it starts with.
        let mut e = halftone(None);
        e.params[RADIUS] = json!("16 pt");
        rescale(&mut e, 150.0 / 72.0);
        assert!((radius(&e) - 33.333333333333336).abs() < 1e-9);
        // Other effects keep their parameters.
        let mut blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 8.0}), visible: true };
        rescale(&mut blur, 300.0 / 72.0);
        assert_eq!(blur.params, json!({"radius": 8.0}));
    }

    /// The fix reaches an object in an opacity mask in a group, and the art beside it stays shared.
    #[test]
    fn a_fix_copies_only_the_objects_that_need_it() {
        let group = |id: u64, children: Vec<Arc<Node>>| Node::group(crate::NodeId(id), children);
        let mut found = group(1, vec![]);
        found.appearance.effects.push(halftone(Some(8.0)));
        let mask = crate::OpacityMask::new(found, true);
        let (masked, plain) = (group(2, vec![]).with_mask(Some(Box::new(mask))), group(3, vec![Arc::new(group(4, vec![]))]));
        let before = Arc::new(group(5, vec![Arc::new(masked), Arc::new(plain)]));
        let mut after = before.clone();
        node(&mut after, HALFTONE, &mut |e| e.params[RADIUS] = json!(9.0));
        let in_mask = |n: &Node| radius(&n.children().unwrap()[0].extras().mask.as_ref().unwrap().art.appearance.effects[0]);
        assert_eq!((in_mask(&before), in_mask(&after)), (8.0, 9.0));
        assert!(Arc::ptr_eq(&before.children().unwrap()[1], &after.children().unwrap()[1]), "the group without one");
        let mut same = after.clone();
        node(&mut same, "blur.gaussian", &mut |_| panic!("no such effect"));
        assert!(Arc::ptr_eq(&same, &after));
    }

    #[test]
    fn only_documents_before_version_3_are_converted_once() {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 300.0;
        let mut style = d.graphic_styles.first().cloned().unwrap();
        style.appearance.effects.push(halftone(Some(8.0)));
        d.graphic_styles.push(style);
        let fresh = d.clone();
        d.migrate_halftone_radii();
        assert_eq!(d, fresh, "a new document's radii are already pixels");
        d.version = 1;
        d.migrate_halftone_radii();
        assert_eq!(d.version, FORMAT_VERSION);
        let r = d.graphic_styles.last().map(|s| radius(&s.appearance.effects[0])).unwrap();
        assert!((r - 33.333333333333336).abs() < 1e-9, "{r}");
        let once = d.clone();
        d.migrate_halftone_radii();
        assert_eq!(d, once, "converted documents are left alone");
    }

    #[test]
    fn radii_go_back_to_points_for_an_older_app_and_return_unchanged() {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 300.0;
        let mut style = d.graphic_styles.first().cloned().unwrap();
        style.appearance.effects.push(halftone(Some(100.0)));
        style.appearance.effects.push(halftone(Some(4.0)));
        d.graphic_styles.push(style);
        let r = |d: &Document, i: usize| d.graphic_styles.last().map(|s| radius(&s.appearance.effects[i])).unwrap();
        d.halftone_radii_to_points();
        assert_eq!(d.version, 2, "reopened here, it converts back");
        assert!((r(&d, 0) - 24.0).abs() < 1e-9, "100 px at 300 ppi is 24 pt: {}", r(&d, 0));
        assert_eq!(r(&d, 1), 4.0, "0.96 pt is under the 4 pt the older app takes");
        let points = d.clone();
        d.halftone_radii_to_points();
        assert_eq!(d, points, "already in points");
        d.migrate_halftone_radii();
        assert!((r(&d, 0) - 100.0).abs() < 1e-9, "{}", r(&d, 0));
    }

    /// A radius outside the 4 to 127 pt that an older app takes is reported, one that fits is not:
    /// those that opened from such an app's file fit again whatever the resolution, rounding aside.
    #[test]
    fn radii_an_older_app_cannot_take_are_reported() {
        let styled = |ppi: f64, radius: Option<f64>, visible: bool| {
            let mut d = Document::new(100.0, 100.0);
            d.raster_effects_ppi = ppi;
            let mut style = d.graphic_styles.first().cloned().unwrap();
            style.appearance.effects.push(Effect { visible, ..halftone(radius) });
            d.graphic_styles.push(style);
            d
        };
        for (ppi, px, limited) in [
            (72.0, Some(4.0), false),
            (72.0, Some(127.0), false),
            (300.0, Some(100.0), false),
            (300.0, Some(8.0), true), // 1.92 pt
            (300.0, None, true),
            (36.0, Some(100.0), true), // 200 pt
        ] {
            for visible in [true, false] {
                let mut d = styled(ppi, px, visible);
                assert_eq!(d.halftone_radii_to_points(), limited, "{px:?} px at {ppi} ppi, visible: {visible}");
                assert!(!d.halftone_radii_to_points(), "{px:?} px at {ppi} ppi: already in points");
            }
        }
        for ppi in [150.0, 220.0, 300.0, 350.0, 600.0] {
            for pt in [4.0, 5.0, 7.0] {
                let mut d = styled(ppi, Some(pt), true);
                d.version = 1;
                d.migrate_halftone_radii();
                assert!(!d.halftone_radii_to_points(), "{pt} pt opened at {ppi} ppi");
            }
        }
    }

    /// Shaper face and edge edits paint with appearances of their own, and brush definitions keep
    /// their art as JSON: their radii convert both ways too.
    #[test]
    fn shaper_edits_and_brushes_are_converted_both_ways() {
        use crate::shaper::{FaceEdit, FaceSelector, ShaperSpec};
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 300.0;
        d.version = 1;
        let mut look = Appearance::default_art();
        look.effects = vec![halftone(Some(8.0))];
        let face = FaceEdit {
            selector: FaceSelector { sources: vec![0], anchor: craft_geom::Point::ZERO },
            erase: false,
            erase_edges: false,
            paint_source: None,
            merge: None,
            paint: Some(look),
        };
        let mut shaper = Node::group(d.alloc_id(), vec![]);
        shaper.extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![face], edges: vec![] }));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, shaper).unwrap();
        let effect = serde_json::to_value(halftone(Some(8.0))).unwrap();
        d.unknown.insert(BRUSHES.into(), json!([{"name": "B", "art": {"id": 99, "appearance": {"effects": [effect]}}}]));
        let radii = |d: &Document| {
            let shaper = d.layers[0].children().and_then(|c| c.first()).cloned().unwrap();
            let paint = shaper.extras().shaper.as_ref().and_then(|s| s.faces[0].paint.clone()).unwrap();
            let brush = d.unknown[BRUSHES][0]["art"]["appearance"]["effects"][0]["params"][RADIUS].as_f64().unwrap();
            (radius(&paint.effects[0]), brush)
        };
        d.migrate_halftone_radii();
        let (face, brush) = radii(&d);
        assert!((face - 33.333333333333336).abs() < 1e-9, "the face edit: {face}");
        assert!((brush - 33.333333333333336).abs() < 1e-9, "the brush: {brush}");
        assert_eq!(d.unknown[BRUSHES][0]["art"]["appearance"]["effects"][0]["params"]["channel1"], json!(108.0));
        d.halftone_radii_to_points();
        let (face, brush) = radii(&d);
        assert!((face - 8.0).abs() < 1e-9 && (brush - 8.0).abs() < 1e-9, "back in points: {face}, {brush}");
    }

    /// A type path's own effects and a Repeater's stored boundary effects hold the radius in pixels
    /// in documents of every version, while the object's own effect is converted.
    #[test]
    fn type_paths_and_stored_boundary_effects_keep_their_radii() {
        let mut look = Appearance::default_art();
        look.effects = vec![halftone(Some(30.0))];
        let square = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut text = crate::TextObject::point(craft_geom::Point::new(10.0, 10.0), "Hi", crate::CharStyle::default());
        text.kind = crate::TextKind::Area { frame: square() };
        text.type_path_paint = Some(Box::new(look.clone()));
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 300.0;
        let [type_id, repeat_id, tile, boundary] = [d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id()];
        let mut area = Node::new(type_id, NodeKind::Text(Box::new(text)));
        area.appearance = look.into();
        let plain = |id| Arc::new(Node::path(id, square(), Appearance::default_art()));
        let mut spec = crate::RepeatSpec::repeater(vec![plain(tile)], plain(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        let effects = vec![halftone(Some(30.0))];
        grid.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion { outline: None, effects }));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, area).unwrap();
        d.insert(Some(l), 0, Node::new(repeat_id, NodeKind::Repeat(spec))).unwrap();
        let radii = |d: &Document| {
            let area = d.node(type_id).unwrap();
            let NodeKind::Text(t) = &area.kind else { panic!("the type") };
            let NodeKind::Repeat(r) = &d.node(repeat_id).unwrap().kind else { panic!("the Repeater") };
            let RepeatKind::Repeater(grid) = &r.kind else { panic!("a Repeater") };
            let stored = grid.boundary_distortion.as_ref().unwrap();
            [radius(&area.appearance.effects[0]), radius(&t.type_path_paint.as_ref().unwrap().effects[0]), radius(&stored.effects[0])]
        };
        d.halftone_radii_to_points();
        let [own, frame, stored] = radii(&d);
        assert!((own - 7.2).abs() < 1e-9, "30 px at 300 ppi is 7.2 pt: {own}");
        assert_eq!([frame, stored], [30.0, 30.0], "saved for an older app");
        d.migrate_halftone_radii();
        let [own, frame, stored] = radii(&d);
        assert!((own - 30.0).abs() < 1e-9, "in pixels again: {own}");
        assert_eq!([frame, stored], [30.0, 30.0], "opened here");
    }

    #[test]
    fn the_pattern_being_edited_is_converted_as_it_was() {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 300.0;
        let id = d.alloc_id();
        let mut look = Appearance::default_art();
        look.effects = vec![halftone(Some(8.0))];
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let tile = Arc::new(Node::path(id, square, look));
        let original = Some(crate::PatternDef::new("Tile", vec![tile]));
        d.pattern_edit = Some(crate::PatternEdit { pattern: "Tile".into(), layer: crate::NodeId(0), original });
        d.version = 1;
        d.migrate_halftone_radii();
        let art = &d.pattern_edit.as_ref().unwrap().original.as_ref().unwrap().art[0];
        assert!((radius(&art.appearance.effects[0]) - 33.333333333333336).abs() < 1e-9, "the tile Cancel puts back");
    }
}
