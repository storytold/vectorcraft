//! How many objects and anchors an imported drawing may hold.

use craft_cdr::Warning;
use vectorcraft_doc::Document;
use vectorcraft_doc::geom::path::MAX_READ_ANCHORS;
use vectorcraft_doc::node::MAX_READ_NODES;
use vectorcraft_doc::source::{Chunks, need_memory};

use super::shapes::Builder;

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
    /// Anchors of paths, clipping paths, masks, guide paths, text frames, text paths, pattern art
    /// and arrowheads.
    pub(super) anchors: usize,
    /// Ruler guides, layer objects including text and bitmaps, masks, and pattern art. Layers are excluded.
    pub(super) objects: usize,
}

impl Room {
    /// What one chunk may hold: as much as a saved document is read with, less the objects that
    /// [`super::MAX_LAYERS`] layers take.
    pub(super) const FULL: Room = Room { anchors: MAX_READ_ANCHORS, objects: MAX_READ_NODES - super::MAX_LAYERS };

    /// [`Self::FULL`] for each of `chunks`.
    pub(super) fn of(chunks: Chunks) -> Self {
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

    /// The anchors and objects the document has.
    fn taken(&self) -> Room {
        let all = Room::of(self.chunks);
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

    /// Whether `doc`, the document made, has more than the objects and anchors of `most`, with which a
    /// saved document is read. Only a document that took more than one chunk may hold is counted.
    pub(super) fn is_too_large_to_save(&self, doc: &Document, most: (usize, usize)) -> bool {
        let taken = self.taken();
        if taken.anchors <= Room::FULL.anchors && taken.objects <= Room::FULL.objects {
            return false;
        }
        let (objects, anchors) = doc.native_read_size();
        objects > most.0 || anchors > most.1
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_cdr::model as cd;
    use vectorcraft_doc::geom::path::with_anchor_budget;
    use vectorcraft_doc::node::with_node_budget;
    use vectorcraft_doc::{Node, NodeKind};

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
        }
    }

    /// Whether `doc` reads back with at most `anchors` anchors and `objects` objects.
    fn reads_within(doc: &Document, anchors: usize, objects: usize) -> bool {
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
        let group = cd::Object::Group { objects: vec![curve(5), curve(7)], flags: cd::Flags::default() };
        for (what, objects, guides, takes) in [
            ("group", vec![group], vec![], (12, 3)),
            ("clip", vec![clipped(true)], vec![], (18, 5)),
            ("arrowhead", vec![arrow()], vec![], (5, 1)),
            ("guides", vec![curve(2)], vec![guide(0.0), guide(90.0), guide(45.0)], (4, 4)),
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
            let left = [b.room.anchors, b.room.objects, b.copies_left, b.pattern_art_left, b.cells_left, b.text_paths_left];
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
        assert!(!b.is_too_large_to_save(&doc, (0, 0)), "it took no more than one chunk may hold");
        b.room.objects -= Room::FULL.objects;
        assert!(!b.is_too_large_to_save(&doc, (objects, anchors)));
        assert!(b.is_too_large_to_save(&doc, (objects - 1, anchors)));
        assert!(b.is_too_large_to_save(&doc, (objects, anchors - 1)));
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
}
