//! How many objects and anchors an imported drawing may hold.

use craft_cdr::Warning;
use craft_cdr::model as cd;
use kurbo::Affine;
use vectorcraft_doc::appearance::{AppearanceItem, Arrowhead};
use vectorcraft_doc::geom::path::MAX_READ_ANCHORS;
use vectorcraft_doc::node::MAX_READ_NODES;
use vectorcraft_doc::source::{Chunks, need_memory};
use vectorcraft_doc::{Document, Node};

use super::shapes::{Builder, outline_of};

/// The objects that are made between two checks of the free memory, and as many times
/// [`ANCHORS_EACH`] anchors.
const CHECK_OBJECTS: usize = 1 << 16;
/// The checks of the free memory start after as many objects or anchors as this many steps.
const FREE_STEPS: usize = 16;
/// The anchors that count as one object for the checks of the free memory.
const ANCHORS_EACH: usize = 8;
/// About the bytes that storing one pixel of a bitmap takes: its RGBA or CMYK value, and the encoded copy.
const PIXEL_MEMORY: u64 = 8;

/// How many anchors and objects the document may still get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Room {
    /// Anchors of paths, clipping paths, masks, guide paths, text frames, text paths, pattern art,
    /// arrowheads and the paths of blends.
    pub(super) anchors: usize,
    /// Ruler guides, layer objects including text, bitmaps and blends, masks, and pattern art. Layers are excluded.
    pub(super) objects: usize,
}

impl Room {
    /// What one chunk may hold: as much as a saved document is read with, less the objects that
    /// [`super::MAX_LAYERS`] layers take.
    pub(super) const FULL: Room = Room { anchors: MAX_READ_ANCHORS, objects: MAX_READ_NODES - super::MAX_LAYERS };

    /// What a copy of `n` takes, with the objects in it, its opacity mask and its arrowheads.
    pub(super) fn of(n: &Node) -> Room {
        let heads = n.appearance.items.iter().flat_map(|item| match item {
            AppearanceItem::Stroke(l) => [l.start_arrow.as_ref(), l.end_arrow.as_ref()],
            AppearanceItem::Fill(_) => [None, None],
        });
        let head_anchors = heads.flatten().map(|head| if let Arrowhead::Custom(c) = head { c.path.anchor_count() } else { 0 });
        let own = Room { anchors: head_anchors.fold(n.own_anchors(), usize::saturating_add), objects: 1 };
        let mask = n.extras().mask.as_deref().map(|mask| Room::of(&mask.art));
        n.children().into_iter().flatten().map(|c| Room::of(c)).chain(mask).fold(own, Room::and)
    }

    /// What the document takes for `objects`, the curves and groups of curves a `.cmx` file holds,
    /// when none is left out.
    pub(super) fn of_curves<'a>(objects: impl IntoIterator<Item = &'a cd::Object>) -> Room {
        let none = Room { anchors: 0, objects: 0 };
        objects.into_iter().fold(none, |sum, o| {
            let inside = match o {
                cd::Object::Shape(s) => {
                    let anchors = outline_of(&s.geometry, Affine::IDENTITY).map_or(0, |(path, _)| path.anchor_count());
                    Room { anchors, objects: 0 }
                }
                cd::Object::Group { objects, .. } | cd::Object::Clip { objects, .. } => Room::of_curves(objects),
                cd::Object::Image(_) | cd::Object::Text(_) => none,
            };
            sum.and(inside).and(Room { anchors: 0, objects: 1 })
        })
    }

    /// This room and `other` together.
    fn and(self, other: Room) -> Room {
        Room { anchors: self.anchors.saturating_add(other.anchors), objects: self.objects.saturating_add(other.objects) }
    }

    /// [`Self::FULL`] for each of `chunks`.
    pub(super) fn in_chunks(chunks: Chunks) -> Self {
        Self { anchors: chunks.count(Self::FULL.anchors), objects: chunks.count(Self::FULL.objects) }
    }
}

impl Builder {
    /// Takes `anchors` and `objects` from what the document may still get. When it may not get
    /// that many of either, or the memory ran out, this takes nothing, notes the limits warning and
    /// returns false.
    #[must_use]
    pub(super) fn take_room(&mut self, anchors: usize, objects: usize) -> bool {
        let left = self.room.anchors.checked_sub(anchors).zip(self.room.objects.checked_sub(objects));
        let Some((anchors, objects)) = left.filter(|_| self.has_memory()) else {
            self.note(Warning::TooDeep);
            return false;
        };
        self.room = Room { anchors, objects };
        true
    }

    /// Gives back `room` that [`Self::take_room`] took for something the document does not get.
    pub(super) fn give_back(&mut self, room: Room) {
        self.room = self.room.and(room);
    }

    /// The anchors and objects the document has.
    fn taken(&self) -> Room {
        let all = Room::in_chunks(self.chunks);
        Room { anchors: all.anchors.saturating_sub(self.room.anchors), objects: all.objects.saturating_sub(self.room.objects) }
    }

    /// Whether there is memory for more objects. When memory checks are on, they start once the
    /// drawing has many objects.
    fn has_memory(&mut self) -> bool {
        if self.checks_memory && !self.no_memory {
            let taken = self.taken();
            let steps = taken.objects.saturating_add(taken.anchors / ANCHORS_EACH) / CHECK_OBJECTS;
            if steps >= FREE_STEPS && steps > self.memory_checks {
                self.memory_checks = steps;
                self.no_memory = need_memory(0).is_err();
            }
        }
        !self.no_memory
    }

    /// Whether there is memory to store a bitmap of `pixels` pixels. When memory checks are on, they
    /// run for a large bitmap, and once for many small ones.
    pub(super) fn has_memory_for_pixels(&mut self, pixels: u64) -> bool {
        if self.checks_memory && !self.no_memory {
            let bytes = pixels.saturating_mul(PIXEL_MEMORY);
            self.no_memory = self.pixel_memory.take(bytes, bytes).is_err();
        }
        !self.no_memory
    }

    /// Whether `doc`, the document made, has more than the objects and anchors of `most`, the limits a
    /// save has ([`SAVE_LIMITS`](vectorcraft_doc::node::SAVE_LIMITS)). Only a document that took more than
    /// one chunk may hold is counted.
    pub(super) fn is_too_large_to_save(&self, doc: &Document, most: Option<(usize, usize)>) -> bool {
        let Some(most) = most else { return false };
        let taken = self.taken();
        if taken.anchors <= Room::FULL.anchors && taken.objects <= Room::FULL.objects {
            return false;
        }
        let (objects, anchors) = doc.native_read_size();
        objects > most.0 || anchors > most.1
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Arc;

    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::geom::path::with_anchor_budget;
    use vectorcraft_doc::node::with_node_budget;

    use super::super::{CmxPages, cmx_opens_whole, cmx_opens_within, cmx_pages_opened};
    use super::*;

    fn outline(behind_fill: bool) -> cd::Outline {
        let (cap, join) = (cd::Cap::Butt, cd::Join::Miter);
        cd::Outline { width: 1.0, color: cd::Color::Gray(1.0), cap, join, dashes: vec![], behind_fill, scale_with: false }
    }

    fn line_path(anchors: u32) -> cd::Path {
        let segments = (1..anchors).map(|i| cd::Segment::Line(cd::Pt { x: f64::from(i), y: 0.0 })).collect();
        cd::Path { subpaths: vec![cd::SubPath { start: cd::Pt { x: 0.0, y: 0.0 }, segments, closed: false }] }
    }

    /// An open path of `anchors` anchors.
    fn curve(anchors: u32) -> cd::Object {
        cd::Object::Shape(Box::new(cd::Shape::new(cd::Geometry::Path(line_path(anchors)), cd::Matrix::IDENTITY, None, Some(outline(false)))))
    }

    /// A line that ends in an arrowhead of three anchors.
    fn arrow() -> cd::Object {
        let end = Some(super::super::arrows::tests::triangle());
        let line = cd::Shape::new(cd::Geometry::Path(line_path(2)), cd::Matrix::IDENTITY, None, Some(outline(false)));
        cd::Object::Shape(Box::new(cd::Shape { arrowheads: cd::Arrowheads { start: None, end }, ..line }))
    }

    /// A curve with 10 anchors clipped by a rectangle.
    fn clipped(behind_fill: bool) -> cd::Object {
        let square = cd::Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] };
        let container = Box::new(cd::Shape::new(square, cd::Matrix::IDENTITY, Some(cd::Color::Gray(0.5)), Some(outline(behind_fill))));
        cd::Object::Clip { container, objects: vec![curve(10)] }
    }

    fn drawing(objects: Vec<cd::Object>, guides: Vec<cd::Guideline>) -> cd::Drawing {
        let layer = cd::Layer { name: "L".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects, guides };
        cd::Drawing {
            version: 1300,
            page_size: None,
            pages: vec![cd::Page { size: None, layers: vec![layer] }],
            master: vec![],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        }
    }

    /// Whether `doc` reads back with at most `anchors` anchors and `objects` objects.
    pub(in super::super) fn reads_within(doc: &Document, anchors: usize, objects: usize) -> bool {
        let mut saved = doc.clone();
        saved.guides_to_saved();
        let json = serde_json::to_string(&saved).unwrap();
        with_anchor_budget(anchors, || with_node_budget(objects, || serde_json::from_str::<Document>(&json).is_ok()))
    }

    /// Everything the document stores counts: it reads back with what the import took and one
    /// object for each layer, and not with one anchor or one object less.
    #[test]
    fn a_drawing_takes_what_its_saved_document_is_read_with() {
        let guide = |angle: f64| cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle, hidden: false };
        let hidden = |angle: f64| cd::Guideline { hidden: true, ..guide(angle) };
        let group = cd::Object::Group { objects: vec![curve(5), curve(7)], flags: cd::Flags::default() };
        for (what, objects, guides, takes) in [
            ("group", vec![group], vec![], (12, 3)),
            ("clip", vec![clipped(true)], vec![], (18, 5)),
            ("arrowhead", vec![arrow()], vec![], (5, 1)),
            ("guides", vec![curve(2)], vec![guide(0.0), guide(90.0), guide(45.0)], (4, 4)),
            ("hidden guides", vec![curve(2)], vec![hidden(0.0), hidden(90.0), hidden(45.0)], (4, 4)),
        ] {
            let mut b = Builder::new();
            let doc = b.document(&drawing(objects, guides));
            let (anchors, objects) = (Room::FULL.anchors - b.room.anchors, Room::FULL.objects - b.room.objects);
            assert_eq!((anchors, objects), takes, "{what}");
            let objects = objects + doc.layers.len();
            assert!(reads_within(&doc, anchors, objects), "{what}");
            assert!(!reads_within(&doc, anchors - 1, objects), "{what}: anchors");
            assert!(!reads_within(&doc, anchors, objects - 1), "{what}: objects");
            assert!(!b.notes.contains(&Warning::TooDeep), "{what}");
        }
    }

    /// A written `.cmx` file opens whole with the anchors and objects its import takes, a path written as
    /// several curves in a group included, and not with one anchor or one object less.
    #[test]
    fn a_cmx_file_opens_whole_with_what_its_import_takes() {
        let most = craft_cdr::MAX_CURVE_POINTS;
        let long = curve(u32::try_from(most + 1).unwrap());
        // The long path is two curves in a group, and both have the point where they meet.
        for (what, objects, takes) in [("curves", vec![curve(2), curve(3)], (5, 2)), ("long path", vec![long], (most + 2, 3))] {
            let bytes = craft_cdr::write_cmx(&drawing(objects, vec![]), craft_cdr::Limits::default()).unwrap().bytes;
            let mut b = Builder::new();
            b.document(&craft_cdr::read_cmx(&bytes, craft_cdr::Limits::default()).unwrap());
            let (anchors, objects) = (Room::FULL.anchors - b.room.anchors, Room::FULL.objects - b.room.objects);
            assert_eq!((anchors, objects), takes, "{what}");
            assert!(cmx_opens_within(&bytes, anchors, objects), "{what}");
            assert!(!cmx_opens_within(&bytes, anchors - 1, objects), "{what}: anchors");
            assert!(!cmx_opens_within(&bytes, anchors, objects - 1), "{what}: objects");
            // Room for any number of one of them does not make up for the other.
            assert!(!cmx_opens_within(&bytes, anchors - 1, usize::MAX), "{what}: anchors alone");
            assert!(!cmx_opens_within(&bytes, usize::MAX, objects - 1), "{what}: objects alone");
            assert!(cmx_opens_whole(&bytes), "{what}");
        }
        assert!(!cmx_opens_within(&[0; 32], 0, 0), "a file that can't be read");
    }

    /// Pages past the document's range and layers past the most a drawing opens with are left out of the
    /// document, and layers that pages share count once.
    #[test]
    fn pages_and_layers_past_the_limits_do_not_open_whole() {
        let drawing_of = |pages: usize, width: f64, layers: usize| {
            let mut d = drawing(vec![curve(2)], vec![]);
            let layer = d.pages[0].layers[0].clone();
            let layers = (0..layers).map(|i| cd::Layer { name: format!("L{i}"), ..layer.clone() }).collect();
            d.pages = vec![cd::Page { size: Some((width, 100.0)), layers }; pages];
            d
        };
        let max_layers = super::super::MAX_LAYERS;
        for (pages, width, layers, whole) in
            [(2, 150_000.0, 1, true), (30, 150_000.0, 1, false), (1, 100.0, max_layers + 1, false), (2, 100.0, max_layers / 2 + 1, true)]
        {
            assert_eq!(cmx_pages_opened(drawing_of(pages, width, layers)).whole, whole, "{pages} pages of {width} pt, {layers} layers");
        }
    }

    /// `pages` pages `width` wide, each with a line from `x` to `x` + 1 from its center, in a group or not.
    fn pages_with_a_line(pages: usize, width: f64, x: f64, grouped: bool) -> cd::Drawing {
        let matrix = cd::Matrix([1.0, 0.0, 0.0, 1.0, x, 0.0]);
        let line = cd::Shape::new(cd::Geometry::Path(line_path(2)), matrix, None, Some(outline(false)));
        let line = cd::Object::Shape(Box::new(line));
        let object = if grouped { cd::Object::Group { objects: vec![line], flags: cd::Flags::default() } } else { line };
        let mut d = drawing(vec![object], vec![]);
        let layers = d.pages[0].layers.clone();
        d.pages = vec![cd::Page { size: Some((width, 100.0)), layers }; pages];
        d
    }

    /// Pages and art that fit only until the file rounds their sizes and coordinates to 0.1 µm do not open
    /// whole.
    #[test]
    fn what_the_rounding_of_the_file_puts_past_the_range_does_not_open_whole() {
        for (pages, width, x, whole) in [(30, 133_298.533332, 0.0, false), (25, 159_900.0, 81_584.997665, false), (25, 159_900.0, 81_584.0, true)] {
            let d = pages_with_a_line(pages, width, x, false);
            let bytes = craft_cdr::write_cmx(&d, craft_cdr::Limits::default()).unwrap().bytes;
            let mut b = Builder::new();
            b.document(&craft_cdr::read_cmx(&bytes, craft_cdr::Limits::default()).unwrap());
            assert_eq!(b.notes.contains(&Warning::TooDeep), !whole, "the import of {pages} pages of {width} pt, a line at {x}");
            assert_eq!(cmx_pages_opened(d).whole, whole, "{pages} pages of {width} pt, a line at {x}");
        }
    }

    /// Art that the place of its page puts past the document's range does not open whole, in a group or
    /// not, though every page fits.
    #[test]
    fn art_past_the_range_does_not_open_whole() {
        // The center of the last page is at 3,920,006.5 pt.
        let drawing_at = |x, grouped| pages_with_a_line(25, 159_965.0, x, grouped);
        for (x, grouped, whole) in [(79_900.0, false, true), (79_900.0, true, true), (80_000.0, false, false), (80_000.0, true, false)] {
            let mut b = Builder::new();
            assert_eq!(b.document(&drawing_at(x, grouped)).artboards.len(), 25);
            assert_eq!(b.notes.contains(&Warning::TooDeep), !whole, "the import at {x}, grouped: {grouped}");
            assert_eq!(cmx_pages_opened(drawing_at(x, grouped)).whole, whole, "{x}, grouped: {grouped}");
        }
    }

    /// A page side past the shortest or longest one opens at another length than the file gives, and is
    /// found also when art is left out. A side that the file rounds to the shortest one is not.
    #[test]
    fn page_sides_past_the_limits_are_found_as_the_file_holds_them() {
        for (pages, width, x, whole, resized) in [
            (1, 1.0, 0.0, true, false),
            // 3,527.5 units, which the file holds as 3,528, more than 1 pt.
            (1, 0.9999212598425197, 0.0, true, false),
            (1, 0.5, 0.0, true, true),
            (1, 163_830.0, 0.0, true, false),
            (1, 163_831.0, 0.0, true, true),
            (24, 163_831.0, 160_000.0, false, true),
        ] {
            let d = pages_with_a_line(pages, width, x, false);
            // Pages without a size of their own take the drawing's.
            let mut inherited = d.clone();
            inherited.page_size = Some((width, 100.0));
            inherited.pages.iter_mut().for_each(|p| p.size = None);
            for drawing in [d, inherited] {
                let bytes = craft_cdr::write_cmx(&drawing, craft_cdr::Limits::default()).unwrap().bytes;
                let mut b = Builder::new();
                b.document(&craft_cdr::read_cmx(&bytes, craft_cdr::Limits::default()).unwrap());
                assert_eq!(b.pages_cut || b.pages_enlarged, resized, "the import of {pages} pages of {width} pt");
                assert_eq!(cmx_pages_opened(drawing), CmxPages { whole, resized }, "{pages} pages of {width} pt, a line at {x}");
            }
        }
    }

    /// The room of a copy is what the object itself took, its opacity mask included.
    #[test]
    fn a_copy_takes_the_room_of_its_object() {
        let group = cd::Object::Group { objects: vec![curve(5), arrow(), clipped(true)], flags: cd::Flags::default() };
        let mut b = Builder::new();
        let nodes = b.objects(&[group], kurbo::Affine::IDENTITY);
        let [node] = nodes.as_slice() else { panic!("{nodes:?}") };
        let room = Room::of(node);
        assert_eq!(room, Room { anchors: 28, objects: 8 });
        b.give_back(room);
        assert_eq!(b.room, Room::FULL);

        let mut masked = Node::clone(node);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(node), true)));
        assert_eq!(Room::of(&masked), room.and(room));
    }

    /// The anchor counts of the paths in `nodes`, bottom to top.
    fn anchor_counts(nodes: &[Arc<Node>]) -> Vec<usize> {
        let count = |n: &Arc<Node>| match &n.kind {
            NodeKind::Path { path, .. } => path.anchor_count(),
            kind => panic!("{kind:?}"),
        };
        nodes.iter().map(count).collect()
    }

    /// A shape past the anchors or the objects a saved document is read with is left out with the
    /// limits warning, and smaller ones after it still open.
    #[test]
    fn shapes_past_what_a_saved_document_may_hold_are_left_out() {
        // Front to back, so the curve of 2 anchors is read last.
        let objects = [curve(2), curve(6), curve(5)];
        for (room, kept, warned) in [
            (Room { anchors: 13, objects: 3 }, vec![5, 6, 2], false),
            (Room { anchors: 10, objects: 3 }, vec![5, 2], true),
            (Room { anchors: 13, objects: 2 }, vec![5, 6], true),
        ] {
            let mut b = Builder::new();
            b.room = room;
            let nodes = b.objects(&objects, kurbo::Affine::IDENTITY);
            assert_eq!(anchor_counts(&nodes), kept, "{room:?}");
            assert_eq!(b.notes, if warned { vec![Warning::TooDeep] } else { vec![] }, "{room:?}");
        }
    }

    /// A group, a clipping group, an arrowhead and a guide that do not fit are left out with the
    /// limits warning. A line whose arrowhead does not fit stays, and so does a clipping group
    /// whose outline does not. A group that would be empty takes nothing.
    #[test]
    fn other_parts_past_what_a_saved_document_may_hold_are_left_out() {
        let group = || cd::Object::Group { objects: vec![curve(5)], flags: cd::Flags::default() };
        let empty = cd::Object::Group { objects: vec![], flags: cd::Flags::default() };
        for (what, objects, room, kept, notes) in [
            ("group", vec![group()], Room { anchors: 5, objects: 0 }, 0, vec![Warning::TooDeep]),
            ("group with a dropped child", vec![curve(2), group()], Room { anchors: 2, objects: 1 }, 1, vec![Warning::TooDeep]),
            ("empty group", vec![empty], Room { anchors: 0, objects: 0 }, 0, vec![]),
            ("clipping path", vec![clipped(true)], Room { anchors: 3, objects: 5 }, 0, vec![Warning::TooDeep]),
            ("clipping group", vec![clipped(false)], Room { anchors: 14, objects: 1 }, 0, vec![Warning::TooDeep]),
            ("arrowhead", vec![arrow()], Room { anchors: 4, objects: 1 }, 1, vec![Warning::TooDeep]),
        ] {
            let mut b = Builder::new();
            b.room = room;
            let nodes = b.objects(&objects, kurbo::Affine::IDENTITY);
            assert_eq!((nodes.len(), b.notes), (kept, notes), "{what}");
            if kept == 0 {
                assert_eq!(b.room, room, "{what}");
            }
        }
        // The clipping group gets room before the outline and outer group.
        for (room, paired) in
            [(Room { anchors: 17, objects: 5 }, false), (Room { anchors: 18, objects: 4 }, false), (Room { anchors: 18, objects: 5 }, true)]
        {
            let mut b = Builder::new();
            b.room = room;
            let nodes = b.objects(&[clipped(true)], kurbo::Affine::IDENTITY);
            let [node] = nodes.as_slice() else { panic!("{nodes:?}") };
            let NodeKind::Group { children, clip } = &node.kind else { panic!("{:?}", node.kind) };
            assert_eq!((children.len(), *clip), (2, !paired), "{room:?}");
            if !paired {
                assert_eq!(anchor_counts(children), [4, 10], "{room:?}");
                assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }), "{room:?}");
            }
            assert_eq!(b.notes, if paired { vec![] } else { vec![Warning::TooDeep] }, "{room:?}");
        }
        for (angle, room) in [
            (0.0, Room { anchors: 2, objects: 0 }),
            (45.0, Room { anchors: 1, objects: 1 }),
            (45.0, Room { anchors: 2, objects: 0 }),
            (f64::NAN, Room::FULL),
        ] {
            let mut b = Builder::new();
            b.room = room;
            let doc = b.document(&drawing(vec![], vec![cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle, hidden: false }]));
            let left: usize = doc.layers.iter().filter_map(|l| l.children()).map(Vec::len).sum();
            assert_eq!((left, b.notes.as_slice()), (0, [Warning::TooDeep].as_slice()), "{angle}: {room:?}");
            assert_eq!(b.room, room, "{angle}: {room:?}");
        }
    }

    /// Every total of a drawing of two chunks is that of two drawings.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_drawing_may_hold_as_much_for_each_chunk() {
        let guides = vec![cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle: 0.0, hidden: false }; super::super::MAX_GUIDES + 1];
        let d = drawing(vec![], guides);
        for (chunks, kept, notes) in [(1, super::super::MAX_GUIDES, vec![Warning::TooDeep]), (2, super::super::MAX_GUIDES + 1, vec![])] {
            let mut b = Builder::in_chunks(Chunks::of(chunks, 1));
            let doc = b.document(&d);
            assert_eq!((doc.layers[0].children().map(Vec::len), b.notes), (Some(kept), notes), "{chunks}");
        }
        let totals = |chunks| {
            let b = Builder::in_chunks(Chunks::of(chunks, 1));
            let left = [b.room.anchors, b.room.objects, b.copies_left, b.pattern_art_left, b.cells_left, b.text_paths_left, b.blend_copies_left];
            (left, b.recolored_left)
        };
        let ((one, pixels), two) = (totals(1), totals(2));
        assert_eq!(two, (one.map(|n| 2 * n), 2 * pixels));
    }

    /// The free memory of a drawing of more than one chunk is checked once it has many objects, and
    /// nothing more is made when little is left.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_large_drawing_ends_when_the_memory_runs_out() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
        let takes = |chunks, objects, free| {
            let mut b = Builder::in_chunks(Chunks::of(chunks, 1));
            b.room.objects -= objects;
            let took = with_free(Some(free), None, || b.take_room(2, 1));
            assert_eq!((took, b.notes.is_empty()), (!b.no_memory, !b.no_memory), "{chunks} {objects} {free}");
            took
        };
        let many = FREE_STEPS * CHECK_OBJECTS;
        assert!(takes(1, many, 0), "one chunk");
        assert!(takes(2, many - 1, 0), "few objects");
        assert!(takes(2, many, SPARE_MEMORY));
        assert!(!takes(2, many, SPARE_MEMORY - 1));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_drawing_past_what_a_saved_document_may_hold_is_too_large_to_save() {
        let mut b = Builder::in_chunks(Chunks::of(2, 1));
        let doc = b.document(&drawing(vec![curve(2), curve(3)], vec![]));
        let (objects, anchors) = doc.native_read_size();
        assert!(!b.is_too_large_to_save(&doc, Some((0, 0))), "it took no more than one chunk may hold");
        b.room.objects -= Room::FULL.objects;
        assert!(!b.is_too_large_to_save(&doc, Some((objects, anchors))));
        assert!(b.is_too_large_to_save(&doc, Some((objects - 1, anchors))));
        assert!(b.is_too_large_to_save(&doc, Some((objects, anchors - 1))));
        assert!(!b.is_too_large_to_save(&doc, vectorcraft_doc::node::SAVE_LIMITS), "a desktop save has no limit for the whole file");
    }

    /// Storing a bitmap needs free memory when the drawing has more than one chunk.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_bitmap_is_not_stored_without_free_memory() {
        use super::super::portion::CHECK_BYTES;
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
        let raster = Arc::new(cd::Raster { width: 2, height: 1, pixels: cd::Pixels::Gray(vec![0, 255]), alpha: None });
        let stores = |chunks, free| {
            let mut b = Builder::in_chunks(Chunks::of(chunks, 1));
            // The bitmaps before this one took all but its bytes of what is stored between two checks.
            assert!(b.pixel_memory.take(CHECK_BYTES - 2 * PIXEL_MEMORY, 0).is_ok());
            let stored = with_free(Some(free), None, || b.stored_bitmap(&raster, [None, None]));
            assert_eq!((stored.is_none(), b.doc.images.is_empty()), (b.no_memory, b.no_memory), "{chunks} {free}");
            !b.no_memory
        };
        assert!(stores(1, 0), "one chunk");
        assert!(stores(2, SPARE_MEMORY + 2 * PIXEL_MEMORY));
        assert!(!stores(2, SPARE_MEMORY + 2 * PIXEL_MEMORY - 1));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_checked_drawing_of_one_chunk_ends_when_the_memory_runs_out() {
        use super::super::portion::CHECK_BYTES;
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let checked = || {
            let mut b = Builder::new();
            b.checks_memory = true;
            b
        };
        with_free(Some(SPARE_MEMORY - 1), None, || {
            let mut b = checked();
            b.room.objects -= FREE_STEPS * CHECK_OBJECTS - 1;
            assert!(b.take_room(0, 1));
            assert!(!b.take_room(0, 1));
            assert!(b.no_memory);

            let mut b = checked();
            let raster = Arc::new(cd::Raster { width: 2, height: 1, pixels: cd::Pixels::Gray(vec![0, 255]), alpha: None });
            assert!(b.pixel_memory.take(CHECK_BYTES - 2 * PIXEL_MEMORY, 0).is_ok());
            assert!(b.stored_bitmap(&raster, [None, None]).is_none());
            assert!(b.doc.images.is_empty());
            assert!(b.no_memory);
        });
    }

    #[test]
    fn each_line_needs_room_for_its_shared_arrowhead() {
        let line = arrow();
        let mut b = Builder::new();
        b.room = Room { anchors: 7, objects: 2 };
        let nodes = b.objects(&[line.clone(), line], kurbo::Affine::IDENTITY);
        assert_eq!(anchor_counts(&nodes), [2, 2]);
        assert_eq!(nodes.iter().filter(|n| n.appearance.stroke().unwrap().end_arrow.is_some()).count(), 1);
        assert_eq!(b.notes, [Warning::TooDeep]);
    }

    #[test]
    fn a_clip_keeps_its_path_when_its_contents_do_not_fit() {
        let mut b = Builder::new();
        b.room = Room { anchors: 13, objects: 3 };
        let nodes = b.objects(&[clipped(false)], kurbo::Affine::IDENTITY);
        let [node] = nodes.as_slice() else { panic!("{nodes:?}") };
        let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
        assert_eq!(anchor_counts(children), [4]);
        assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
        assert_eq!(b.room, Room { anchors: 9, objects: 1 });
        assert!(b.frames_emptied);
        assert_eq!(b.notes, [Warning::TooDeep]);
    }

    #[test]
    fn a_clipped_bitmap_that_cannot_be_stored_takes_no_room() {
        let mut clip = line_path(3);
        clip.subpaths[0].segments[1] = cd::Segment::Line(cd::Pt { x: 1.0, y: 1.0 });
        clip.subpaths[0].closed = true;
        let img = cd::Image {
            raster: Arc::new(cd::Raster { width: 2, height: 1, pixels: cd::Pixels::Gray(vec![0]), alpha: None }),
            matrix: cd::Matrix::IDENTITY,
            clip: Some(clip),
            fill: None,
            outline: None,
            mono: None,
            opacity: 1.0,
            blend: cd::Blend::Normal,
            flags: cd::Flags::default(),
        };
        let mut b = Builder::new();
        assert!(b.image(&img, kurbo::Affine::IDENTITY).is_none());
        assert_eq!(b.room, Room::FULL);
        assert_eq!(b.bitmaps_left_out, 1);
        assert!(b.notes.is_empty());
    }

    #[test]
    fn art_on_a_layer_past_the_limit_takes_no_room() {
        let max_layers = super::super::MAX_LAYERS;
        // The first layer is read last.
        let mut d = drawing(vec![curve(2)], vec![]);
        d.pages[0].layers.extend((0..max_layers).map(|i| cd::Layer {
            name: format!("L{i}"),
            kind: cd::LayerKind::Drawing,
            flags: cd::Flags::default(),
            objects: vec![],
            guides: vec![],
        }));
        let mut b = Builder::new();
        let doc = b.document(&d);
        assert_eq!(doc.layers.len(), max_layers);
        assert_eq!(b.room, Room::FULL);
        assert_eq!(b.notes, [Warning::TooDeep]);
    }

    /// Hidden guides that are left out, for want of a layer or of room, take none from a shape read
    /// after them.
    #[test]
    fn hidden_guides_leave_the_room_to_the_shapes_shown() {
        for (what, more_layers) in [("no layer left", super::super::MAX_LAYERS - 1), ("no room left", 1)] {
            for angle in [0.0, 45.0] {
                // The first layer is read last.
                let mut d = drawing(vec![curve(2)], vec![]);
                d.pages[0].layers.extend((0..more_layers).map(|i| cd::Layer {
                    name: format!("L{i}"),
                    kind: cd::LayerKind::Drawing,
                    flags: cd::Flags::default(),
                    objects: vec![],
                    guides: vec![],
                }));
                d.pages[0].layers.last_mut().unwrap().guides.push(cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle, hidden: true });
                let mut b = Builder::new();
                b.room = Room { anchors: 2, objects: 1 };
                let doc = b.document(&d);
                assert_eq!(doc.layers.len(), more_layers + 1, "{what}, {angle} degrees");
                let art: Vec<Arc<Node>> = doc.layers.iter().filter_map(|l| l.children()).flatten().cloned().collect();
                assert_eq!(anchor_counts(&art), [2], "{what}, {angle} degrees");
                assert_eq!((b.room, b.notes), (Room { anchors: 0, objects: 0 }, vec![Warning::TooDeep]), "{what}, {angle} degrees");
            }
        }
    }

    /// As many hidden guides as a document may have leave a place for a guide shown that is read after
    /// them.
    #[test]
    fn hidden_guides_leave_the_number_of_guides_to_those_shown() {
        let most = super::super::MAX_GUIDES;
        let guide = |hidden: bool| cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle: 0.0, hidden };
        let guides = (0..=most).map(|i| guide(i < most)).collect();
        let mut b = Builder::new();
        let doc = b.document(&drawing(vec![curve(2)], guides));
        let counts: Vec<(bool, usize)> = doc
            .layers
            .iter()
            .map(|l| (l.visible, l.children().into_iter().flatten().filter(|n| matches!(n.kind, NodeKind::RulerGuide { .. })).count()))
            .collect();
        assert_eq!(counts, [(true, 1), (false, most - 1)]);
        assert_eq!(b.notes, [Warning::TooDeep]);
    }

    /// With a place for one hidden guide, a hidden guide path whose anchors have no room leaves it to a
    /// ruler guide.
    #[test]
    fn a_hidden_guide_path_without_room_leaves_its_place_to_a_ruler_guide() {
        let shown = super::super::MAX_GUIDES - 1;
        let guide = |angle: f64, hidden: bool| cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle, hidden };
        for (anchors, paths, rulers) in [(3, 0, 1), (4, 1, 0)] {
            let mut guides = vec![guide(45.0, true), guide(0.0, true)];
            guides.extend((0..shown).map(|_| guide(0.0, false)));
            let mut b = Builder::new();
            // The curve takes two anchors and one object.
            b.room = Room { anchors, objects: shown + 3 };
            let doc = b.document(&drawing(vec![curve(2)], guides));
            let hidden: Vec<&Arc<Node>> = doc.layers.iter().filter(|l| !l.visible).filter_map(|l| l.children()).flatten().collect();
            let made = hidden.iter().filter(|n| matches!(n.kind, NodeKind::RulerGuide { .. })).count();
            assert_eq!((hidden.len() - made, made), (paths, rulers), "{anchors} anchors");
            assert_eq!(b.notes, [Warning::TooDeep], "{anchors} anchors");
        }
    }
}
