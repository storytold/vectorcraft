//! The paths and type that Expand, Create Outlines and Outline Stroke leave as they are because their
//! outlines would change the faces that a 3D effect on an object around them builds, and the paths that
//! Expand leaves because a Pathfinder or Vector Bevel effect around them takes their shapes.

use std::collections::{BTreeSet, HashSet};

use craft_geom::{Rect, shapes};
use serde_json::Value;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, TextObject};
use vectorcraft_flatten::expand::only_shapes;
use vectorcraft_render::effects;

use super::effectcmd::{FacesAround, OperationsAround, held_by_faces, held_by_operations};
use super::expand::report_left_because;
use super::pathops::outlinable;
use super::{EngineError, Result};

/// The warning of Create Outlines and Outline Stroke for objects that they left as they are, and their error
/// when they left them all.
const FACES_STAY: &str = "Some objects were left as they are because replacing them would change what a 3D effect around them draws \
     (expand the appearance of the object with that effect first)";

/// The paths and type found so far that stay as they are to keep the faces of the 3D effects around them.
#[derive(Default)]
pub(super) struct KeptFaces {
    around: FacesAround,
    kept: BTreeSet<NodeId>,
}

impl KeptFaces {
    /// Notes `n` when `keeps`, and returns that.
    fn note(&mut self, n: &Node, keeps: bool) -> bool {
        if keeps {
            self.kept.insert(n.id);
        }
        keeps
    }

    pub(super) fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    /// Is there a 3D effect around object `id` of `d` that builds faces?
    fn any_around(&mut self, d: &Document, id: NodeId) -> bool {
        self.around.hold(d, id, false, || true)
    }

    /// Is there a 3D effect around object `id` of `d` that builds faces, is there one that builds solids, and is
    /// there a Revolve? The same art in the place of two objects with the same answers keeps the same paths and type.
    pub(super) fn effects_around(&mut self, d: &Document, id: NodeId) -> [bool; 3] {
        let kinds: [fn(&str) -> bool; 3] = [effects::is_three_d, effects::is_solid_effect, effects::is_revolve];
        kinds.map(|counts| self.around.hold_by(d, id, counts, || true))
    }

    /// Does path `l` have more than one fill or stroke that paints, and a 3D effect around object `at` that builds
    /// its solids from them together? The art of one of them, apart from the others, would get a solid of its own.
    /// `at` is `l`, or the object of `d` whose art holds `l`. The fills and strokes of a path in a compound shape
    /// ([`only_shapes`]) give no solid.
    pub(super) fn splits_solid(&mut self, d: &Document, l: &Node, at: NodeId) -> bool {
        let splits = !only_shapes(d, l) && self.around.hold(d, at, true, || effects::paints_twice(d, l));
        self.note(l, splits)
    }

    /// Does path `l` keep its fills: because of [`Self::splits_solid`], or because a fill has geometry effects of its
    /// own? The faces leave those out, and expanding the fill applies them. `at` as for [`Self::splits_solid`].
    pub(super) fn keeps_fills(&mut self, d: &Document, l: &Node, at: NodeId) -> bool {
        let moved = !only_shapes(d, l) && self.around.hold(d, at, false, || reshapes_paint(l, |i| matches!(i, AppearanceItem::Fill(_))));
        self.note(l, moved) || self.splits_solid(d, l, at)
    }

    /// Does path `l` keep its strokes? It does because of [`Self::splits_solid`], and where the 3D effect draws a
    /// brushed stroke of it as a plain one, as the outlines of that stroke are the art of its brush. It does where a
    /// stroke has geometry effects of its own, which the faces leave out and the outlines have. Revolve turns the
    /// path of a stroke, and would turn the outlines of the stroke. `false` for a path without strokes to outline.
    pub(super) fn keeps_strokes(&mut self, d: &Document, l: &Node, at: NodeId) -> bool {
        let stroked = l.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
        if !stroked {
            return false;
        }
        let other_shape = || effects::paints_with_a_brush(l) || reshapes_paint(l, |i| matches!(i, AppearanceItem::Stroke(_)));
        let keeps = !only_shapes(d, l) && (self.around.hold(d, at, false, other_shape) || self.around.hold_by(d, at, effects::is_revolve, || true));
        self.note(l, keeps) || self.splits_solid(d, l, at)
    }

    /// Does type `n` stay type? It does where its outlines would give a 3D effect around object `at` more fills and
    /// strokes or split its solids. Type in a compound shape ([`only_shapes`]) only gives shapes, which its outlines
    /// do not change. `at` as for [`Self::splits_solid`].
    pub(super) fn keeps_type(&mut self, d: &Document, n: &Node, at: NodeId) -> bool {
        let (below, above) = n.appearance.split_contents();
        let keeps = !only_shapes(d, n)
            && (self.around.hold(d, at, false, || effects::paints_type_in_more_than_one_look(n))
                || (below.iter().any(effects::paints) && above.iter().any(effects::paints) && self.around.hold(d, at, true, || true)));
        self.note(n, keeps)
    }

    /// The `result` of a command that left the noted objects as they are. They are listed in its reply with a
    /// warning, and are the reason for its error when that is `nothing`, the one for having nothing to change.
    pub(super) fn report(&self, result: Result<Value>, nothing: &str) -> Result<Value> {
        if self.is_empty() {
            return result;
        }
        match result {
            Ok(mut reply) => {
                let kept: Vec<NodeId> = self.kept.iter().copied().collect();
                report_left_because(&mut reply, &kept, FACES_STAY);
                Ok(reply)
            }
            Err(EngineError::Other(message)) if message == nothing => Err(EngineError::Other(FACES_STAY.into())),
            Err(error) => Err(error),
        }
    }
}

/// Has one of the fills and strokes of `l` that `picked` picks and that draw a geometry effect of its own?
fn reshapes_paint(l: &Node, picked: fn(&AppearanceItem) -> bool) -> bool {
    l.appearance.items.iter().any(|i| picked(i) && effects::draws_effects(l, i) && effects::has_geometry(i.effects()))
}

/// The Pathfinder and Vector Bevel effects around the paths that Expand looks at, and whether a path kept its
/// fills or strokes for one. The outlines of a stroke and the art of a gradient or pattern fill would give the
/// effect other shapes than the path does.
#[derive(Default)]
pub(super) struct KeptShapes {
    around: OperationsAround,
    found: bool,
}

impl KeptShapes {
    /// Did no path keep its fills or strokes?
    pub(super) fn is_empty(&self) -> bool {
        !self.found
    }

    /// Does such an effect take the shapes of path `l` of `d`?
    pub(super) fn take(&mut self, d: &Document, l: &Node) -> bool {
        self.around.take(d, l.id)
    }

    /// Does path `l` of `d` keep the fills or strokes that it has to expand, because such an effect takes its
    /// shapes? Notes that one did.
    pub(super) fn keep(&mut self, d: &Document, l: &Node) -> bool {
        self.keep_if(d, l, || true)
    }

    /// Does such an effect take the shapes of path `l` of `d`? Notes that a path kept fills or strokes when `expands`
    /// tells that `l` has some to expand.
    pub(super) fn keep_if(&mut self, d: &Document, l: &Node, expands: impl FnOnce() -> bool) -> bool {
        let keeps = self.take(d, l);
        self.found = self.found || (keeps && expands());
        keeps
    }
}

/// What Expand leaves as it is in the selection: to keep the faces of the 3D effects around it or what the
/// Pathfinder and Vector Bevel effects around it draw, or because the own fills and strokes of a group around it
/// stay.
#[derive(Default)]
pub(super) struct Unexpanded {
    /// The objects that stay whole.
    pub(super) whole: HashSet<NodeId>,
    /// Those of them in a group or an envelope that stays: blends, Repeats, Intertwine groups and placed documents
    /// outside such an object expand before Expand Appearance.
    pub(super) live: HashSet<NodeId>,
    /// The paths that keep their fills, and the type whose outlines do.
    pub(super) fills: HashSet<NodeId>,
    /// The paths that keep their strokes, and the type whose outlines do.
    pub(super) strokes: HashSet<NodeId>,
}

impl Unexpanded {
    /// Those in the objects `roots` of `d`. `baked` tells whether Expand takes its Expand Appearance step, which
    /// leaves objects with everything in them ([`held_by_faces`], [`held_by_operations`]).
    pub(super) fn under(
        d: &Document,
        roots: &[NodeId],
        (faces, shapes): (&mut KeptFaces, &mut OperationsAround),
        baked: impl FnOnce() -> bool,
    ) -> Self {
        let mut stays = Self::default();
        let mut around = false;
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            if faces.any_around(d, n.id) {
                around = true;
                stays.add(d, n, None, faces);
            }
            if shapes.take(d, n.id) {
                around = true;
                stays.add_painted(n);
            }
        }
        if around && baked() {
            let mut held = held_by_faces(d, roots);
            held.extend(held_by_operations(d, roots, shapes));
            for n in held.iter().filter_map(|id| d.node(*id)) {
                n.walk(&mut |c| _ = stays.whole.insert(c.id));
                if matches!(n.kind, NodeKind::Group { .. }) {
                    n.walk(&mut |c| _ = stays.live.insert(c.id));
                }
            }
        }
        stays
    }

    /// Those in `art`, which takes the place of object `at` of `d`. An instance shows the art of its symbol with a
    /// visible root, whether the root is hidden in the symbol or not.
    pub(super) fn in_art(d: &Document, art: &Node, at: NodeId, (faces, shapes): (&mut KeptFaces, &mut OperationsAround)) -> Self {
        let mut stays = Self::default();
        if faces.any_around(d, at) {
            stays.add(d, art, Some(at), faces);
        }
        if shapes.take(d, at) {
            stays.add_painted(art);
        }
        stays
    }

    /// Adds everything in `n` to what keeps its fills and strokes: a Pathfinder or Vector Bevel effect takes the
    /// shapes of `n`.
    fn add_painted(&mut self, n: &Node) {
        n.walk(&mut |c| {
            self.fills.insert(c.id);
            self.strokes.insert(c.id);
        });
    }

    fn add(&mut self, d: &Document, n: &Node, at: Option<NodeId>, faces: &mut KeptFaces) {
        // Expand Appearance makes art of an object with a 3D effect and of what it holds.
        if n.appearance.effects.iter().any(|e| e.visible && effects::is_three_d(&e.id)) {
            return;
        }
        let place = at.unwrap_or(n.id);
        match &n.kind {
            NodeKind::Text(t) => {
                if faces.keeps_type(d, n, place) {
                    self.whole.insert(n.id);
                } else if faces.any_around(d, place) {
                    self.add_outlines(d, n, t, place, faces);
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.add_path(d, n, place, faces),
            _ => {
                if n.is_compound_shape() {
                    self.add_path(d, n, place, faces);
                }
                // Hidden members of the art give no faces. Those of the document are checked where they are.
                for c in n.children().into_iter().flatten().filter(|c| at.is_none() || c.visible) {
                    self.add(d, c, at, faces);
                }
            }
        }
    }

    /// Adds type `n` (`t`), which becomes outlines, to those that keep their strokes or fills when all of its
    /// outlines do. Those have the paint of the characters, and the fills and strokes of the type below and above
    /// them.
    fn add_outlines(&mut self, d: &Document, n: &Node, t: &TextObject, at: NodeId, faces: &mut KeptFaces) {
        let (below, above) = n.appearance.split_contents();
        let own = [below, above].map(|items| Appearance { items: items.to_vec(), ..Appearance::default() });
        let runs = t.runs.iter().filter(|run| !run.text.trim().is_empty()).map(|run| run.style.appearance());
        let (mut strokes, mut fills) = (true, true);
        for look in runs.chain(own) {
            let stroked = look.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
            let filled = look.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)) && effects::paints(i));
            // The answers depend on the paint, and not on the shape.
            let outline = Node::path(n.id, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), look);
            strokes &= !stroked || faces.keeps_strokes(d, &outline, at);
            fills &= !filled || faces.keeps_fills(d, &outline, at);
        }
        if strokes {
            self.strokes.insert(n.id);
        }
        if fills {
            self.fills.insert(n.id);
        }
    }

    fn add_path(&mut self, d: &Document, l: &Node, at: NodeId, faces: &mut KeptFaces) {
        let strokes = faces.keeps_strokes(d, l, at);
        if strokes {
            self.strokes.insert(l.id);
        }
        // The fills of a compound shape expand once its strokes are outlined, which makes it a path.
        if faces.keeps_fills(d, l, at) || (strokes && l.is_compound_shape()) {
            self.fills.insert(l.id);
        }
    }
}
