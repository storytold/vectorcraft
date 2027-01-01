//! What clipping masks show of the art that the Shape Builder and Live Paint take.

use super::fill_area::{Masks, clip_to_with, mask_in, mask_of, mask_outline, middle, shown_pieces, shows_through, split};
use super::lookup::{fill_closes, node_outline};
use super::mask::Area;
use super::*;

/// Does the Shape Builder take clip group `n` of `doc` as one input, the area of its clipping path?
/// It does when something in the group paints an area: a path with a fill that draws, an image, type
/// or other art that is not a path. The members of any other clip group (only stroked paths, or only
/// further clip groups) and of a clipped layer are inputs of their own, cut to the mask
/// ([`shown`]).
pub fn is_clip_input(doc: &Document, n: &Node) -> bool {
    let NodeKind::Group { children, clip: true } = &n.kind else { return false };
    let mask = n.clipping_path().map(|m| m.id);
    n.extras().shaper.is_none() && children.iter().any(|c| Some(c.id) != mask && paints_area(doc, c))
}

/// The input indices of clip groups taken as one shape, in paint order.
pub fn clip_inputs(doc: &Document, leaves: &[&Node]) -> Vec<usize> {
    leaves.iter().enumerate().filter(|(_, n)| is_clip_input(doc, n)).map(|(i, _)| i).collect()
}

/// Does `n` paint an area itself, outside any clip group in it?
fn paints_area(doc: &Document, n: &Node) -> bool {
    n.visible
        && n.opacity > 0.0
        && match &n.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. } | NodeKind::RulerGuide { .. } => false,
            NodeKind::Path { .. } | NodeKind::Compound { .. } => n.appearance.has_drawn_fill() && encloses(doc, n),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => !n.clips() && children.iter().any(|c| paints_area(doc, c)),
            _ => true,
        }
}

/// Does path or compound path `n` have a closed subpath, or an open one whose fill encloses an area?
fn encloses(doc: &Document, n: &Node) -> bool {
    let Some((path, _)) = node_outline(n) else { return false };
    path.subpaths.iter().any(|sp| sp.closed) || path.subpaths.iter().any(po::encloses_area) && fill_closes(doc, n)
}

/// The area clip group `n` shows, with its fill rule: its clipping path as it clips, with the inline
/// graphics of its type measured from the symbols of `doc`. None when it clips to nothing.
pub fn clip_area(doc: &Document, n: &Node) -> Option<(PathData, FillRule)> {
    mask_outline(doc, n)?.1
}

/// Does clipping path `mask` clip by its own outline ([`node_outline`]): a path or compound path that
/// no live effect reshapes?
pub fn clips_by_own_outline(mask: &Node) -> bool {
    matches!(mask.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && vectorcraft_effects::reshaped_clip_outline(mask).is_none()
}

/// Is `n` or anything in it locked?
fn holds_locked(n: &Node) -> bool {
    n.locked || n.children().into_iter().flatten().any(|c| holds_locked(c))
}

/// May the Shape Builder change `n`, one of [`builder_members`](super::builder_members) of `doc`? Not
/// when it is hidden or locked, nor when it is a clip group that holds a locked object, which a new
/// clipping path would hide or show.
pub fn builder_takes(doc: &Document, n: &Node) -> bool {
    n.visible && !n.locked && !(is_clip_input(doc, n) && holds_locked(n))
}

/// The objects around each of `leaves` in `doc`, from its layer down to the leaf itself.
pub(super) fn lines_of(doc: &Document, leaves: &[&Node]) -> Vec<Vec<NodeId>> {
    let paths = doc.index_paths(leaves.iter().map(|l| l.id));
    leaves.iter().map(|l| paths.get(&l.id).and_then(|p| doc.ancestry_at(p)).unwrap_or_default()).collect()
}

/// Is the last object of `line` ([`lines_of`]) inside an object that clips?
pub(super) fn is_masked(doc: &Document, line: &[NodeId]) -> bool {
    line.split_last().is_some_and(|(_, around)| around.iter().any(|a| doc.node(*a).is_some_and(Node::clips)))
}

/// `shape`, the outline of the last object of `line` ([`lines_of`]), cut to where every clipping
/// mask around that object shows it. A closed subpath keeps the area it encloses, filled or not.
/// None when the masks hide all of it, and when a mask cannot cut it ([`Uncut`]), so the Shape
/// Builder leaves the object as it is.
pub(super) fn shown(doc: &Document, line: &[NodeId], shape: po::Shape, masks: &mut Masks) -> Option<po::Shape> {
    try_shown(doc, line, shape, masks).ok().flatten()
}

/// Cut `shape` to its masks, reporting a failed cut separately from a hidden shape.
pub(super) fn try_shown(doc: &Document, line: &[NodeId], shape: po::Shape, masks: &mut Masks) -> Result<Option<po::Shape>, Uncut> {
    let Some((_, around)) = line.split_last() else { return Ok(Some(shape)) };
    let mut out = shape;
    for a in around {
        let Some((mask, outline)) = masks.entry(*a).or_insert_with(|| mask_in(doc, *a)) else { continue };
        if line.contains(mask) {
            continue;
        }
        let Some(m) = outline else { return Ok(None) };
        let Some(part) = cut(out, true, m)? else { return Ok(None) };
        out = part;
    }
    Ok(Some(out))
}

/// Keep each closed contour that the masks around `id` show in part or in full. None if a cut fails.
pub fn retain_shown_contours(doc: &Document, id: NodeId, path: PathData) -> Option<PathData> {
    let line = doc.ancestry(id)?;
    let mut masks = Masks::new();
    let mut kept = Vec::new();
    for contour in path.subpaths {
        let shape = po::Shape::new(PathData::single(contour.clone()), FillRule::NonZero, 0);
        if try_shown(doc, &line, shape, &mut masks).ok()?.is_some() {
            kept.push(contour);
        }
    }
    Some(PathData::new(kept))
}

/// The first of `places` whose surrounding masks show the whole path within the area tolerance.
pub fn first_showing(doc: &Document, places: &[&Node], path: &PathData) -> Option<usize> {
    let lines = lines_of(doc, places);
    let whole = po::Shape::new(path.clone(), FillRule::NonZero, 0);
    let mut masks = Masks::new();
    lines.iter().position(|line| {
        !is_masked(doc, line)
            || shown(doc, line, whole.clone(), &mut masks).is_some_and(|part| {
                part == whole
                    || po::try_boolean(path, whole.rule, &part.path, part.rule, po::BoolOp::Difference, po::DEFAULT_PRECISION).is_ok_and(|outside| {
                        outside.is_empty()
                            || po::try_area(&outside, FillRule::NonZero)
                                .is_ok_and(|hidden| hidden <= 0.01 || po::try_area(path, whole.rule).is_ok_and(|area| hidden <= 1e-6 * area))
                    })
            })
    })
}

/// The path could not be cut to its clipping mask.
#[derive(Debug)]
pub(super) struct Uncut;

/// `shape` cut to `mask` as [`clip_to_with`] cuts it, but unchanged when the mask shows all of it. A
/// subpath whose crossings with the mask cannot be found at once is cut in parts. None when the mask
/// hides all of it.
fn cut(shape: po::Shape, filled: bool, mask: &Area) -> Result<Option<po::Shape>, Uncut> {
    if shows_whole(&shape, filled, mask) {
        return Ok(Some(shape));
    }
    let (key, own) = (shape.key, shape.rule);
    let mut long = vec![];
    let out = clip_to_with(shape, filled, mask, &mut long, |path, own, around| {
        po::try_boolean(path, own, around, mask.rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION)
    })
    .map_err(|_| Uncut)?;
    let mut parts = vec![];
    for part in long.iter().flat_map(|p| &p.subpaths).flat_map(in_parts) {
        // One part that cannot be cut leaves the whole path uncut, so the rest is not tried.
        parts.extend(shown_pieces(&part, mask).ok_or(Uncut)?);
    }
    if parts.is_empty() {
        return Ok(out);
    }
    let mut out = out.unwrap_or_else(|| po::Shape::new(PathData::default(), own, key));
    out.path.subpaths.extend(parts);
    Ok(Some(out))
}

/// `sp` in open parts of at most 1,000 segments.
fn in_parts(sp: &SubPath) -> Vec<SubPath> {
    sp.cut_at(&(0..sp.anchors.len()).step_by(1000).collect())
}

/// Does `mask` show all of `shape`: its outline, and with `filled` its area?
fn shows_whole(shape: &po::Shape, filled: bool, mask: &Area) -> bool {
    let outline = shape
        .path
        .subpaths
        .iter()
        .all(|sp| split(sp, mask).is_some_and(|pieces| pieces.iter().filter_map(middle).all(|(p, dir)| shows_through(mask, p, dir))));
    // An edge of the mask inside the shape can bound a hole in what the mask shows.
    outline && !(filled && mask.has_anchor_in(&Area::new(shape.path.clone(), shape.rule)))
}

/// A path or compound path as the clipping masks around it show it.
pub struct ShownPath<'a> {
    /// The original path or compound path node.
    pub leaf: &'a Node,
    /// What the masks show of the leaf's outline; empty with `uncut`.
    pub path: PathData,
    /// The fill rule of `path`, which can differ from the leaf's.
    pub rule: FillRule,
    /// Whether a mask hides a part of the leaf, so `path` is not the outline of `leaf`.
    pub cut: bool,
    /// Whether cutting the leaf to its masks failed.
    pub uncut: bool,
    /// The opacity of the groups around the leaf inside the object given to [`shown_paths`].
    pub group_opacity: f32,
}

/// Paths and compound paths (as one shape) of a subtree in paint order, cut to where the clipping
/// masks in the subtree show them. Guides, hidden objects, paths that a mask hides and the clipping
/// path of each clip in the subtree are skipped. A clipping path whose clip is not in the subtree counts
/// as any path does: `n` itself, or a path that left its clip and still has the mark
/// ([`Node::is_clipping_path`]). A Live Paint group contributes its faces and edges. Inline graphics in
/// the type of a mask are measured from the symbols of `doc`, which does not have to hold `n`.
pub fn shown_paths<'a>(doc: &Document, n: &'a Node, out: &mut Vec<ShownPath<'a>>) {
    visit_shown(doc, n, &mut vec![], 1.0, &mut |path| {
        out.push(path);
        false
    });
}

/// Whether the masks in `n` show a part, with at least one segment, of one of its [`shown_paths`].
/// A path that could not be cut to its masks counts. The search stops at the first path found.
pub(super) fn shows_an_outline(doc: &Document, n: &Node) -> bool {
    visit_shown(doc, n, &mut vec![], 1.0, &mut |s| s.uncut || s.path.subpaths.iter().any(|sp| sp.segment_count() > 0))
}

/// Gives `visit` the [`shown_paths`] of `n`, with the clipping masks around it and the opacity of the
/// groups around it. Stops when `visit` returns true, and returns whether it did.
fn visit_shown<'a>(doc: &Document, n: &'a Node, masks: &mut Vec<Area>, opacity: f32, visit: &mut impl FnMut(ShownPath<'a>) -> bool) -> bool {
    if !n.visible {
        return false;
    }
    let within = |c: &Node| if matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) { opacity * c.opacity } else { opacity };
    if n.extras().shaper.is_some() {
        return n.children().into_iter().flatten().skip(1).any(|c| visit_shown(doc, c, masks, within(c), visit));
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => shown_path(n, masks, opacity).is_some_and(visit),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let Some((mask, area)) = mask_of(doc, n) else {
                return children.iter().any(|c| visit_shown(doc, c, masks, within(c), visit));
            };
            let Some(area) = area else { return false };
            masks.push(area);
            let stopped = children.iter().filter(|c| c.id != mask).any(|c| visit_shown(doc, c, masks, within(c), visit));
            masks.pop();
            stopped
        }
        _ => false,
    }
}

/// `leaf` cut to `masks`, in groups of opacity `group_opacity`; None when the masks hide all of it.
fn shown_path<'a>(leaf: &'a Node, masks: &[Area], group_opacity: f32) -> Option<ShownPath<'a>> {
    let (path, rule) = node_outline(leaf)?;
    if masks.is_empty() || path.is_empty() {
        return Some(ShownPath { leaf, path, rule, cut: false, uncut: false, group_opacity });
    }
    let filled = leaf.appearance.has_drawn_fill();
    let whole = po::Shape::new(path, rule, 0);
    let mut shape = whole.clone();
    for m in masks {
        shape = match cut(shape, filled, m) {
            Ok(s) => s?,
            Err(Uncut) => return Some(ShownPath { leaf, path: PathData::default(), rule, cut: true, uncut: true, group_opacity }),
        };
    }
    let cut = shape != whole;
    Some(ShownPath { leaf, path: shape.path, rule: shape.rule, cut, uncut: false, group_opacity })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inline graphics in a mask of type are measured from the symbols of the document, also for a
    /// clip group that the document does not hold.
    #[test]
    fn a_mask_of_type_is_measured_with_its_inline_graphics() {
        use vectorcraft_doc::{Appearance, CharStyle, InlineArt, Symbol, TextObject, TextRun};

        let mut d = Document::new(500.0, 500.0);
        let rectangle = |id, r: Rect| Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art());
        // A graphic that is not measured is as wide as it is tall, so one twice as wide moves the letter.
        let symbol = rectangle(d.alloc_id(), Rect::new(0.0, 0.0, 200.0, 100.0));
        d.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(symbol) });
        let style = CharStyle { size: 200.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(100.0, 300.0), "O", style.clone());
        text.runs.insert(0, TextRun::inline(InlineArt::new("Bar"), style));
        let letter = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))));
        let resolved = d.inline_resolved_art(&letter).expect("the bounds are not read yet");
        let r = vectorcraft_effects::clip_outline(&resolved).expect("the type has an outline").0.bounding_box();
        // On the right side of the letter, in the middle of its height.
        let ink = Point::new(r.x1 - 5.0, 230.0);
        let art = rectangle(d.alloc_id(), Rect::from_center_size(ink, (1.0, 1.0)));
        let art_id = art.id;
        let mut clip = Node::group(d.alloc_id(), vec![letter, Arc::new(art)]);
        clip.set_clips(true);

        let without_symbols = Document::new(500.0, 500.0);
        for (doc, shows) in [(&d, true), (&without_symbols, false)] {
            assert_eq!(clip_area(doc, &clip).is_some_and(|(path, rule)| path_contains(&path, rule, ink)), shows);
            let mut shown = vec![];
            shown_paths(doc, &clip, &mut shown);
            let whole: Vec<_> = shown.iter().filter(|s| !s.cut).map(|s| s.leaf.id).collect();
            assert_eq!(whole, if shows { vec![art_id] } else { vec![] });
            assert_eq!(shows_an_outline(doc, &clip), shows);
        }
    }

    /// A clip leaves out its own clipping path. By itself, and in a group that does not clip, a path with the
    /// clipping path mark gives its outline, as a compound path with it does.
    #[test]
    fn a_clipping_path_is_left_out_only_of_the_clip_it_clips() {
        use vectorcraft_doc::Appearance;

        let doc = Document::new(100.0, 100.0);
        let square = |id, side| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art());
        let compound = Node::new(NodeId(4), NodeKind::Compound { children: vec![Arc::new(square(5, 20.0))], rule: FillRule::NonZero });
        // The paths that `n` shows, each with whether a mask cuts it.
        let shown = |n: &Node| {
            let mut shown = vec![];
            shown_paths(&doc, n, &mut shown);
            shown.iter().map(|s| (s.leaf.id.0, s.cut)).collect::<Vec<_>>()
        };
        for (mut mask, id) in [(square(2, 20.0), 2), (compound, 4)] {
            mask.set_clipping_path(true);
            assert_eq!(shown(&mask), [(id, false)]);
            assert!(shows_an_outline(&doc, &mask), "{id}");
            let mut group = Node::group(NodeId(3), vec![Arc::new(square(1, 40.0)), Arc::new(mask)]);
            assert_eq!(shown(&group), [(1, false), (id, false)]);
            group.set_clips(true);
            assert_eq!(shown(&group), [(1, true)]);
        }
    }

    /// An open path with more segments than are cut at once is still cut to the mask.
    #[test]
    fn a_long_open_path_is_cut_to_the_mask() {
        let points: Vec<Point> = (0..12_000).map(|k| Point::new(f64::from(k) * 0.01, f64::from(k % 2))).collect();
        let shape = po::Shape::new(PathData::new(vec![SubPath::polyline(&points, false)]), FillRule::NonZero, 3);
        let corners = [(20.0, -5.0), (60.0, -5.0), (60.0, 5.0), (20.0, 5.0)].map(|(x, y)| Point::new(x, y));
        let mask = PathData::new(vec![SubPath::polyline(&corners, true)]);
        let out = cut(shape, false, &Area::new(mask, FillRule::NonZero)).expect("it can be cut").expect("a part shows");
        let b = out.path.bounds().unwrap();
        assert!(b.x0 >= 19.99 && b.x1 <= 60.01 && b.width() > 39.9, "{b:?}");
        assert_eq!(out.key, 3);
    }

    /// A mask of `teeth` lines up and down between y 0 and 1, 0.0001 pt apart, closed along y 0.
    fn zigzag(teeth: usize) -> Area {
        let points: Vec<Point> = (0..=teeth).map(|k| Point::new(k as f64 * 1e-4, (k % 2) as f64)).collect();
        Area::new(PathData::new(vec![SubPath::polyline(&points, true)]), FillRule::NonZero)
    }

    fn line(y: f64) -> Node {
        let line = PathData::new(vec![SubPath::polyline(&[Point::new(0.0, y), Point::new(30.0, y)], false)]);
        Node::path(NodeId(1), line, Default::default())
    }

    /// An open path in a mask with too many segments to cross it is reported, not dropped.
    #[test]
    fn a_path_that_cannot_be_cut_is_reported() {
        // The closing line runs along y 0, away from the path, so only the teeth count.
        let leaf = line(0.5);
        let shown = shown_path(&leaf, &[zigzag(po::addons::pathtools::MAX_CROSSED_BY_SEGMENTS + 2)], 1.0).expect("the path is listed");
        assert!(shown.uncut && shown.path.is_empty());
    }

    /// The mask with the most segments that can cross a path cuts it: each of the many pieces is
    /// compared only with the mask near it.
    #[test]
    fn the_largest_mask_cuts_a_path_into_all_of_its_pieces() {
        let most = po::addons::pathtools::MAX_CROSSED_BY_SEGMENTS;
        let leaf = line(0.5);
        let shown = shown_path(&leaf, &[zigzag(most)], 1.0).expect("the path is listed");
        assert!(shown.cut && !shown.uncut);
        // Each pair of teeth shows the 0.0001 pt between them.
        assert_eq!(shown.path.subpaths.len(), most / 2);
        assert!((shown.path.length() - 10.0).abs() < 1e-3, "{}", shown.path.length());
    }

    /// The pieces that a detailed mask leaves are cut to a second one around it.
    #[test]
    fn nested_detailed_masks_show_their_overlap() {
        let mut outer = zigzag(20_000).path;
        outer.transform(craft_geom::Affine::translate((0.5, 0.0)));
        let leaf = line(0.5);
        let shown = shown_path(&leaf, &[zigzag(20_000), Area::new(outer, FillRule::NonZero)], 1.0).expect("the path is listed");
        assert!(shown.cut && !shown.uncut);
        // The first mask shows half of the line from 0 to 2, and the second from 0.5 to 2.5.
        assert!((shown.path.length() - 0.75).abs() < 1e-3, "{}", shown.path.length());
    }

    /// A filled path in a mask with many teeth is cut to the teeth over it.
    #[test]
    fn a_filled_path_is_cut_to_the_teeth_over_it() {
        let points: Vec<Point> = (0..=2_000).map(|k| Point::new(f64::from(k), 50.0 * f64::from(k % 2))).collect();
        let mask = Area::new(PathData::single(SubPath::polyline(&points, true)), FillRule::NonZero);
        let square = po::Shape::new(craft_geom::shapes::rectangle(Rect::new(1000.0, 0.0, 1040.0, 25.0)), FillRule::NonZero, 0);
        let out = cut(square, true, &mask).expect("it can be cut").expect("a part shows");
        // Under half the height of the teeth, three quarters of the area are filled.
        let area = po::area(&out.path, out.rule);
        assert!((area - 750.0).abs() < 0.5, "{area}");
    }
}
