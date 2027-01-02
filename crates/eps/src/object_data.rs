//! The data that objects keep and `.ai` files are written without: their attributes and the fold angles
//! that a graph keeps for its marks and lines.

use std::collections::HashSet;

use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_doc::{Document, GraphSpec, Node, ObjectAttributes};

/// The warning when the editing data leaves such data out.
pub(crate) const NOT_IN_EDITING_DATA: &str =
    "notes, URLs, tags, fold angles, Show Center settings and other data of objects are left out of the editing data for other apps";

/// The warning when a legacy `.ai` file leaves it out.
pub(crate) const NOT_IN_LEGACY_FILES: &str = "notes, URLs, tags, fold angles, Show Center settings and other data of objects are left out";

/// Does an object anywhere in `doc`'s art, in the art of its brushes or in the files placed in either keep
/// data that the files are written without? The editing data holds the art of every symbol, pattern, brush
/// and placed file.
pub(crate) fn has_object_data(doc: &Document) -> bool {
    if doc.any_node(keeps_data) {
        return true;
    }
    let mut whole = doc.clone();
    StoredArt::read_all(doc).mount_as_stored(&mut whole);
    // The files are mounted for this search alone. The symbols and patterns of theirs that show join the
    // document's own.
    let _reads = doc.nest_placed_reads();
    let mounted = whole.with_placed_art();
    mounted.any_node(keeps_data) || mounted.placed_art().iter().any(|(_, art)| holds_kept_data(art))
}

/// Does `art`, or an opacity mask in it, hold an object that keeps such data ([`keeps_data`])?
fn holds_kept_data(art: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| found |= keeps_data(n));
    found
}

/// Does `n` itself keep data that the files are written without?
pub(crate) fn keeps_data(n: &Node) -> bool {
    let extras = n.extras();
    extras.attrs.as_deref().is_some_and(|a| holds_data(n, a)) || extras.graph.as_deref().is_some_and(keeps_fold_angle)
}

/// Do the attributes `a` of `n` hold anything? An image map without a URL covers nothing, and Show Center
/// counts where it differs from the default of the object's kind.
fn holds_data(n: &Node, a: &ObjectAttributes) -> bool {
    let ObjectAttributes { show_center, image_map: _, url, note, data, events, classes, svg_id, foreign, tags } = a;
    let texts = !url.is_empty() || !note.is_empty() || svg_id.is_some();
    let lists = !data.is_empty() || !events.is_empty() || !classes.is_empty() || !foreign.is_empty() || !tags.is_empty();
    texts || lists || show_center.is_some_and(|shown| shown != n.shows_center_by_default())
}

fn keeps_fold_angle(g: &GraphSpec) -> bool {
    let lines = &g.label_styles;
    lines.axis_fold_angle.is_some() || lines.ring_fold_angle.is_some() || g.series_paints.iter().any(|slot| slot.fold_angle.is_some())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, ForeignAttribute, ImageMap, LabelStyles, NodeId, ObjectTag, OpacityMask, SeriesPaint};

    use super::*;

    fn square() -> Node {
        Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())
    }

    fn holding(n: Node) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// Each kind of attribute is data of the object. A setting that an object of its kind has anyway
    /// and an image map without a URL are none.
    #[test]
    fn each_attribute_of_an_object_is_data() {
        type Change = fn(&mut ObjectAttributes);
        let cases: [(&str, bool, Change); _] = [
            ("nothing", false, |_| {}),
            ("an image map alone", false, |a| a.image_map = ImageMap::Rectangle),
            ("no center, as by default", false, |a| a.show_center = Some(false)),
            ("a center", true, |a| a.show_center = Some(true)),
            ("a URL", true, |a| a.url = "https://example.com/".into()),
            ("a note", true, |a| a.note = "Cut twice".into()),
            ("data", true, |a| a.data.push(("vc-fold-angle".into(), "45".into()))),
            ("an event", true, |a| a.events.push(("onclick".into(), "f()".into()))),
            ("a class", true, |a| a.classes.push("part".into())),
            ("an SVG id", true, |a| a.svg_id = Some("lid".into())),
            ("an attribute of another namespace", true, |a| {
                a.foreign.push(ForeignAttribute { ns: "urn:plotter".into(), prefix: "plotter".into(), name: "pen".into(), value: "2".into() });
            }),
            ("a tag", true, |a| a.tags.push(ObjectTag { id: 90, name: "part".into(), value: "lid".into() })),
        ];
        for (what, data, change) in cases {
            let mut n = square();
            n.edit_attrs(change);
            assert_eq!(has_object_data(&holding(n)), data, "{what}");
        }
    }

    /// Data in the art of a brush counts, also when no object is painted with the brush.
    #[test]
    fn data_in_the_art_of_a_brush_counts() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
        for noted in [false, true] {
            let mut art = square();
            if noted {
                art.edit_attrs(|a| a.note = "Tip".into());
            }
            let mut doc = holding(square());
            let brush = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, ..ArtBrush::default() }) };
            vectorcraft_brush::store(&mut doc, &[brush]);
            assert_eq!(has_object_data(&doc), noted, "with a note: {noted}");
        }
    }

    /// Data counts in a group, in the art of an opacity mask, and as a fold angle that a graph keeps for
    /// its series or lines.
    #[test]
    fn data_counts_wherever_the_document_keeps_it() {
        let mut noted = square();
        noted.edit_attrs(|a| a.note = "Inside".into());
        let group = |n: Node| Node::group(NodeId(30), vec![Arc::new(n)]);
        let masked = |art: Node| {
            let mut n = Node { id: NodeId(40), ..square() };
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            n
        };
        let graph = |spec: GraphSpec| {
            let mut n = group(square());
            n.extras_mut().graph = Some(spec.into());
            n
        };
        let angled = SeriesPaint { fold_angle: Some(45.0), ..SeriesPaint::default() };
        let axis = LabelStyles { axis_fold_angle: Some(-30.0), ..LabelStyles::default() };
        let cases = [
            ("a plain group", group(square()), false),
            ("a group", group(noted.clone()), true),
            ("a plain mask", masked(square()), false),
            ("a mask", masked(noted), true),
            ("a plain graph", graph(GraphSpec::default()), false),
            ("a series", graph(GraphSpec { series_paints: vec![SeriesPaint::default(), angled], ..GraphSpec::default() }), true),
            ("an axis", graph(GraphSpec { label_styles: axis, ..GraphSpec::default() }), true),
        ];
        for (what, n, data) in cases {
            assert_eq!(has_object_data(&holding(n)), data, "{what}");
        }
    }

    /// Data in the art of masks counts where objects share the masks, and art without data has none.
    #[test]
    fn data_in_shared_masks_counts() {
        for noted in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let mut n = square();
            if noted {
                n.edit_attrs(|a| a.note = "Inside".into());
            }
            for row in vectorcraft_doc::shared_mask_art::rows(&mut doc, &n) {
                assert_eq!(holds_kept_data(&row.art), noted, "{}, with a note: {noted}", row.name);
            }
        }
    }
}
