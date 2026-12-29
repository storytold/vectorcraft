//! What live-effect plug-ins show on the canvas besides their geometry: the overlays of the frame
//! shown ([`crate::CanvasCache::shown`]), which the art marks draw over its art ([`super::marks`]).
//!
//! They come from the plug-ins' cache as drawing that frame left it
//! ([`vectorcraft_render::plugin_overlays`]). Showing them never runs a plug-in, so a slow one
//! can't stall the interface, and a heavy document's overlays wait for the render worker's frame,
//! as its art does. The objects are those the frame drew with their plug-ins
//! ([`PluginEffectObjects`]): Layer Options, Outline view and View › Hide Template apply to overlays
//! as they do to effects. With no live-effect plug-in installed, nothing shows and no object is
//! looked at. With one installed, a new document has only the objects that changed looked at.
//!
//! An object whose results aren't in the cache (the view hasn't reached it, or the cache has let
//! them go) shows nothing, and is looked for again when the cache next changes
//! ([`vectorcraft_plugins::effect::cache_generation`]). Until then it keeps what its other effects
//! made ([`Steps`]), so looking again repeats only its plug-ins' lookups: the interface doesn't run
//! its built-in effects on every change of the cache. An object that hasn't changed keeps its
//! overlays from frame to frame, whatever the cache lets go: drawing keeps such an object's
//! geometry, so it won't run its plug-ins again.
//!
//! Only the overlays drawn are kept: they stop at the most points the canvas draws.

use std::collections::BTreeMap;
use std::sync::Arc;

use vectorcraft_doc::{Document, Node};
use vectorcraft_plugins::overlay::Overlay;
use vectorcraft_render::effects::Steps;
use vectorcraft_render::effects::stroke::with_trim_inner_lobes;
use vectorcraft_render::{PluginEffectObjects, RenderOptions};

/// The overlays of one frame.
pub struct PluginOverlays {
    /// The document the frame drew, and how.
    doc: Arc<Document>,
    opts: RenderOptions,
    /// The stroke trimming setting the frame drew with.
    trim_inner_stroke_lobes: bool,
    /// The plug-ins installed then ([`Plugins::revision`]).
    plugins: u64,
    /// While an object's results weren't in the cache: the cache's generation then
    /// ([`Plugins::generation`]), which these overlays stand for.
    waiting: Option<u64>,
    /// The objects the frame drew with their plug-ins; `None` while no live-effect plug-in is
    /// installed.
    drawn: Option<PluginEffectObjects>,
    /// The objects shown and their overlays, in stacking order.
    objects: Vec<(Arc<Node>, Shown)>,
    /// The objects whose results weren't all in the cache, with what their other effects made
    /// meanwhile.
    looked: Vec<(Arc<Node>, Steps)>,
}

/// What an object shows: its overlays, in the order drawing runs its plug-ins.
type Shown = Arc<[Arc<Overlay>]>;

/// What overlays depend on besides the frame: the plug-ins installed, and their cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plugins {
    /// [`vectorcraft_render::effects::plugin_revision`].
    revision: u64,
    /// [`vectorcraft_plugins::effect::cache_generation`].
    generation: u64,
    /// Whether a live-effect plug-in is installed ([`vectorcraft_plugins::effect::any_installed`]).
    live_effects: bool,
}

impl Plugins {
    fn now() -> Self {
        // The revision first: a plug-in installed after it has another, so these are looked at again.
        let revision = vectorcraft_render::effects::plugin_revision();
        Self { revision, generation: vectorcraft_plugins::effect::cache_generation(), live_effects: vectorcraft_plugins::effect::any_installed() }
    }
}

/// What an object shows, from the plug-ins' cache: `None` while a result isn't there. The steps are
/// the object's own ([`vectorcraft_render::plugin_overlays`]).
type Look<'a> = &'a dyn Fn(&Node, &mut Steps) -> Option<Vec<Arc<Overlay>>>;

impl PluginOverlays {
    /// The overlays of the frame that drew `doc` with `opts`, until they reach `max_points` points:
    /// `old` while it still stands, else collected again, keeping `old`'s for the objects that
    /// haven't changed.
    pub fn of_frame(old: Option<Self>, doc: &Arc<Document>, opts: &RenderOptions, trim: bool, max_points: usize) -> Self {
        // Before looking: a result that comes in meanwhile has the objects looked for again.
        let now = Plugins::now();
        match old {
            Some(o) if o.stands(doc, opts, trim, now) => o,
            old => Self::collect(old, doc, opts, trim, max_points, now, &vectorcraft_render::plugin_overlays),
        }
    }

    /// Whether these are the overlays of a frame that drew `doc`.
    pub(crate) fn are_of(&self, doc: &Arc<Document>) -> bool {
        Arc::ptr_eq(&self.doc, doc)
    }

    /// Whether these are the overlays of the frame that drew `doc` with `opts`, with the plug-ins
    /// installed `now`, and nothing they waited for can have come into the cache.
    fn stands(&self, doc: &Arc<Document>, opts: &RenderOptions, trim: bool, now: Plugins) -> bool {
        Arc::ptr_eq(&self.doc, doc)
            && self.opts == *opts
            && self.trim_inner_stroke_lobes == trim
            && self.plugins == now.revision
            && self.waiting.is_none_or(|g| g == now.generation)
    }

    /// The overlays of the frame that drew `doc` with `opts`, as `look` finds them, until they
    /// reach `max_points` points. Unchanged objects reuse effect steps from `old` with the same
    /// trimming setting, and overlays when the plug-in revision also matches. With no live-effect
    /// plug-in installed there are none, and no object is looked at.
    fn collect(old: Option<Self>, doc: &Arc<Document>, opts: &RenderOptions, trim: bool, max_points: usize, now: Plugins, look: Look<'_>) -> Self {
        let was = old.as_ref().and_then(|o| o.drawn.as_ref());
        let drawn = now.live_effects.then(|| PluginEffectObjects::of_frame(was, doc, opts));
        // Each object by its address: the map holds it, so no other object takes that address.
        let (mut kept, mut looked) = (BTreeMap::new(), BTreeMap::new());
        if let Some(o) = old.filter(|o| o.trim_inner_stroke_lobes == trim) {
            if o.plugins == now.revision {
                kept = o.objects.into_iter().map(|(n, shown)| (Arc::as_ptr(&n), (n, shown))).collect();
            }
            looked = o.looked.into_iter().map(|(n, steps)| (Arc::as_ptr(&n), (n, steps))).collect();
        }
        let (mut objects, mut points, mut waiting) = (Vec::new(), 0usize, Vec::new());
        for n in drawn.iter().flat_map(PluginEffectObjects::objects) {
            if points >= max_points {
                break;
            }
            let shown = match kept.get(&Arc::as_ptr(&n)) {
                Some((_, shown)) => Arc::clone(shown),
                None => {
                    let mut steps = looked.remove(&Arc::as_ptr(&n)).map(|(_, steps)| steps).unwrap_or_default();
                    match with_trim_inner_lobes(trim, || look(&n, &mut steps)) {
                        Some(shown) => Arc::from(shown),
                        None => {
                            waiting.push((n, steps));
                            continue;
                        }
                    }
                }
            };
            points = points.saturating_add(shown.iter().map(|o| o.points()).sum());
            objects.push((n, shown));
        }
        let waiting_since = (!waiting.is_empty()).then_some(now.generation);
        Self {
            doc: doc.clone(),
            opts: opts.clone(),
            trim_inner_stroke_lobes: trim,
            plugins: now.revision,
            waiting: waiting_since,
            drawn,
            objects,
            looked: waiting,
        }
    }

    /// The overlays to draw, in stacking order.
    pub fn overlays(&self) -> impl Iterator<Item = &Arc<Overlay>> {
        self.objects.iter().flat_map(|(_, shown)| shown.iter())
    }

    /// The lines to draw, in stacking order.
    #[cfg(test)]
    fn lines(&self) -> impl Iterator<Item = &vectorcraft_plugins::overlay::Line> {
        self.overlays().flat_map(|o| &o.lines)
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{PathData, Point, Shape, SubPath};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, NodeId};
    use vectorcraft_plugins::overlay::Line;
    use vectorcraft_render::effects::stroke::trims_inner_lobes;
    use vectorcraft_render::effects::{GeomContext, apply_geometry_bez_showing};

    use super::*;

    const NOW: Plugins = Plugins { revision: 1, generation: 1, live_effects: true };

    /// A document of three squares, each with the effect of a live-effect plug-in that isn't
    /// installed: `look` stands in for the cache.
    fn three_squares() -> (Arc<Document>, [NodeId; 3]) {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let mut ids = [NodeId(0); 3];
        for (i, x) in [0.0, 30.0, 60.0].into_iter().enumerate() {
            let corners = [Point::new(x, 0.0), Point::new(x + 20.0, 0.0), Point::new(x + 20.0, 20.0), Point::new(x, 20.0)];
            let mut n = Node::path(
                d.alloc_id(),
                PathData::single(SubPath::polyline(&corners, true)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            n.appearance.effects = vec![Effect { id: "plugin.test.ui.overlays.kept".into(), params: json!({}), visible: true }];
            ids[i] = n.id;
            d.insert(Some(layer), i, n).unwrap();
        }
        (Arc::new(d), ids)
    }

    /// One line at `x` with `points` points.
    fn line_at(x: f32, points: usize) -> Vec<Arc<Overlay>> {
        vec![Arc::new(Overlay { lines: vec![Line { color: [0, 0, 255, 255], width: 0.0, points: vec![[x, 0.0]; points] }] })]
    }

    /// Where each line drawn starts.
    fn starts(o: &PluginOverlays) -> Vec<f32> {
        o.lines().map(|l| l.points[0][0]).collect()
    }

    /// An object that hasn't changed keeps its overlays in the next frame, though the cache has let
    /// them go; while one that has changed isn't in the cache, the overlays wait for the cache to
    /// change, then look for it again.
    #[test]
    fn unchanged_objects_keep_their_overlays() {
        let (d1, [a, b, c]) = three_squares();
        let opts = RenderOptions::default();
        let cached = |n: &Node, _: &mut Steps| Some(line_at(n.id.0 as f32, 2));
        let first = PluginOverlays::collect(None, &d1, &opts, false, 100, NOW, &cached);
        let ids = |ids: &[NodeId]| ids.iter().map(|id| id.0 as f32).collect::<Vec<_>>();
        assert_eq!((starts(&first), first.waiting), (ids(&[a, b, c]), None), "stacking order");
        let mut d2 = (*d1).clone();
        d2.node_mut(b).unwrap().appearance.effects[0].params = json!({"changed": true});
        let d2 = Arc::new(d2);
        assert!(std::ptr::eq(d1.node(a).unwrap(), d2.node(a).unwrap()), "the other squares are the same objects");
        let let_go = |_: &Node, _: &mut Steps| None;
        let second = PluginOverlays::collect(Some(first), &d2, &opts, false, 100, NOW, &let_go);
        assert_eq!((starts(&second), second.waiting), (ids(&[a, c]), Some(NOW.generation)));
        assert!(second.stands(&d2, &opts, false, NOW));
        let later = Plugins { generation: 2, ..NOW };
        assert!(!second.stands(&d2, &opts, false, later), "the cache has changed: look again");
        let third = PluginOverlays::collect(Some(second), &d2, &opts, false, 100, later, &cached);
        assert_eq!((starts(&third), third.waiting), (ids(&[a, b, c]), None));
        // Other plug-ins: nothing is kept.
        let reinstalled = Plugins { revision: 2, ..later };
        assert!(PluginOverlays::collect(Some(third), &d2, &opts, false, 100, reinstalled, &let_go).lines().next().is_none());
    }

    /// An object whose plug-in's result isn't in the cache keeps what its other effects made, and
    /// the next look is given it: when the cache changes, only the plug-in's lookup is repeated.
    /// Once the object shows its overlays, or has changed, it is let go (#3807's review).
    #[test]
    fn a_waiting_object_keeps_what_its_other_effects_made() {
        const ID: &str = "test.ui.overlays.steps";
        let module = wat::parse_str(vectorcraft_plugins::wat::returning(&vectorcraft_plugins::wat::showing_effect(ID), r#"{"objects":[]}"#)).unwrap();
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();
        let (mut d, [a, ..]) = three_squares();
        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 4.0}), visible: true };
        Arc::make_mut(&mut d).node_mut(a).unwrap().appearance.effects =
            vec![offset, Effect { id: vectorcraft_plugins::effect::effect_id(ID), params: json!({}), visible: true }];
        let opts = RenderOptions::default();
        // The real look: the Offset Path runs, and the plug-in, which hasn't, has no result.
        let first = PluginOverlays::collect(None, &d, &opts, false, 100, NOW, &vectorcraft_render::plugin_overlays);
        assert_eq!(first.waiting, Some(NOW.generation));
        let given = std::cell::Cell::new(None);
        let later = Plugins { generation: 2, ..NOW };
        let second = PluginOverlays::collect(Some(first), &d, &opts, false, 100, later, &|n, steps| {
            if n.id == a {
                given.set(Some(steps.is_empty()));
            }
            Some(Vec::new())
        });
        assert_eq!(given.get(), Some(false), "the look is given what the Offset Path made");
        assert!(second.looked.is_empty(), "it shows its overlays: nothing more to keep");
        vectorcraft_plugins::registry::remove(ID);
    }

    /// A frame drawn with different trimming rebuilds both shown overlays and waiting effect steps.
    #[test]
    fn trimming_changes_the_overlays_and_steps_of_unchanged_objects() {
        let (doc, [waiting, ..]) = three_squares();
        let opts = RenderOptions::default();
        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 4.0}), visible: true };
        let before = PluginOverlays::collect(None, &doc, &opts, false, 100, NOW, &|n, steps| {
            if n.id == waiting {
                let path = n.stroke_path().unwrap();
                apply_geometry_bez_showing(std::slice::from_ref(&offset), &path, path.bounding_box(), &GeomContext::of(n), (&mut Vec::new(), steps))
                    .unwrap();
                assert!(!steps.is_empty());
                None
            } else {
                Some(line_at(0.0, 2))
            }
        });
        assert_eq!(starts(&before), vec![0.0, 0.0]);
        assert!(!before.stands(&doc, &opts, true, NOW));
        let after = with_trim_inner_lobes(false, || {
            PluginOverlays::collect(Some(before), &doc, &opts, true, 100, NOW, &|_, steps| {
                assert!(trims_inner_lobes());
                assert!(steps.is_empty());
                Some(line_at(1.0, 2))
            })
        });
        assert_eq!(starts(&after), vec![1.0, 1.0, 1.0]);
    }

    /// Collecting stops once the overlays reach the points drawn: those past them aren't kept, nor
    /// waited for.
    #[test]
    fn collecting_stops_at_the_points_drawn() {
        let (d, _) = three_squares();
        let o = PluginOverlays::collect(None, &d, &RenderOptions::default(), false, 100, NOW, &|_, _| Some(line_at(0.0, 60)));
        assert_eq!((o.objects.len(), o.waiting), (2, None), "60 points, then 120");
    }

    /// 20 moves of one object among 5,000 look at no object while no live-effect plug-in is
    /// installed, and at the object and its layer in each move with one installed. Installing one
    /// between two edits ends that at once: the same document then shows its overlays.
    #[test]
    fn no_object_is_looked_at_without_a_live_effect_plug_in() {
        let (mut d, [first, ..]) = three_squares();
        let layer = d.layers[0].id;
        let doc = Arc::make_mut(&mut d);
        for i in 3..5_000 {
            let mut n = Node::clone(doc.node(first).unwrap());
            n.id = doc.alloc_id();
            n.appearance.effects.clear();
            doc.insert(Some(layer), i, n).unwrap();
        }
        let opts = RenderOptions::default();
        let shows = |n: &Node, _: &mut Steps| Some(line_at(n.id.0 as f32, 2));
        // → the last move's overlays, and how many objects the 20 moves looked at.
        let moves = |d: &mut Arc<Document>, mut o: PluginOverlays, now: Plugins| {
            let mut visited = 0;
            for _ in 0..20 {
                Arc::make_mut(d).node_mut(first).unwrap().transform(craft_geom::Affine::translate((1.0, 0.0)), false);
                assert!(!o.stands(d, &opts, false, now), "another document");
                o = PluginOverlays::collect(Some(o), d, &opts, false, 100, now, &shows);
                visited += o.drawn.as_ref().map_or(0, PluginEffectObjects::visited);
            }
            (o, visited)
        };
        let none = Plugins { live_effects: false, ..NOW };
        let o = PluginOverlays::collect(None, &d, &opts, false, 100, none, &shows);
        let (o, visited) = moves(&mut d, o, none);
        assert_eq!((visited, starts(&o).len()), (0, 0), "nothing to show, and no object looked at");
        let installed = Plugins { revision: 2, ..NOW };
        assert!(!o.stands(&d, &opts, false, installed), "installing a plug-in has them collected again");
        let o = PluginOverlays::collect(Some(o), &d, &opts, false, 100, installed, &shows);
        assert_eq!((o.drawn.as_ref().map(PluginEffectObjects::visited), starts(&o).len()), (Some(5_001), 3), "every object, once");
        let (o, visited) = moves(&mut d, o, installed);
        assert_eq!((visited, starts(&o).len()), (40, 3), "the object moved and its layer, 20 times");
        let removed = Plugins { revision: 3, ..none };
        assert!(!o.stands(&d, &opts, false, removed));
        assert_eq!(starts(&PluginOverlays::collect(Some(o), &d, &opts, false, 100, removed, &shows)).len(), 0, "none once it is removed");
    }
}
