//! The art of a PDF part of several pages put on the layers of the file's editing data. Each page is
//! matched on its own, with the objects that lie on its artboard.

use std::collections::HashMap;

use vectorcraft_doc::LayerColor;

use super::super::layers::page_with_most;
use super::{
    Affine, Arc, ArtPages, Document, MAX_PAIRS, MAX_SEARCHED, Node, NodeId, NodeKind, Object, OnLayers, Pieces, REACH, Rect, Structure, Text, Texts,
    filled, holds_art, in_order, is_page_layer, layers_read, left_empty, object_of, searched, undrawn,
};

/// Most pairs of an object of a page and an object of the layers that are matched on all pages together.
const MAX_PAGE_PAIRS: usize = 8 * MAX_PAIRS;

/// Does the PDF part have the art of the file's layers `own` on other layers than those: on a layer named
/// for a page, or on more layers of one name than the file has?
pub(super) fn scattered(layers: &[Arc<Node>], own: &[Arc<Node>]) -> bool {
    let mut left: HashMap<&str, usize> = HashMap::new();
    for name in own.iter().filter_map(|l| l.name.as_deref()) {
        *left.entry(name).or_default() += 1;
    }
    layers.iter().any(|l| match l.name.as_deref().and_then(|name| left.get_mut(name)) {
        Some(0) => true,
        Some(n) => {
            *n -= 1;
            false
        }
        None => is_page_layer(l) && holds_art(l),
    })
}

/// Has the layer `n` no look of its own, such as a clipping path or an opacity, that its art would lose on
/// another layer? Whether it shows, prints or is locked doesn't count.
fn is_plain(n: &Node) -> bool {
    let NodeKind::Layer { color, .. } = &n.kind else { return false };
    let mut bare = Node { visible: true, locked: false, name: None, ..n.clone() };
    if let NodeKind::Layer { children, printable, .. } = &mut bare.kind {
        children.clear();
        *printable = true;
    }
    bare == Node { name: None, ..Node::layer(n.id, "", *color) }
}

/// The art of a PDF part by its pages.
struct PagesArt {
    /// What each page draws, in painting order.
    drawn: Vec<Vec<Arc<Node>>>,
    /// The layers that the pages don't draw.
    undrawn_layers: Vec<Arc<Node>>,
    /// How many objects have been put on a page.
    placed: usize,
}

impl PagesArt {
    /// The art of `layers`, on pages with the boxes `pages`. `art_pages`: the page that drew each object.
    /// `None` when a layer that shows has a look of its own, or holds one that doesn't show, or when there
    /// are more than [`MAX_PAIRS`] pairs of an object and a page.
    fn of(layers: &[Arc<Node>], pages: &[Rect], art_pages: &ArtPages) -> Option<Self> {
        let mut art = Self { drawn: vec![vec![]; pages.len()], undrawn_layers: vec![], placed: 0 };
        for layer in layers.iter().filter(|l| holds_art(l)) {
            if undrawn(layer, false) {
                art.undrawn_layers.push(layer.clone());
                continue;
            }
            art.add(layer, pages, art_pages)?;
        }
        Some(art)
    }

    /// Adds each object of `layer` to the page that drew it or, when `art_pages` doesn't have that, to the
    /// page with most of it. An object without either uses the previous object's page.
    fn add(&mut self, layer: &Node, pages: &[Rect], art_pages: &ArtPages) -> Option<()> {
        if !is_plain(layer) {
            return None;
        }
        let mut on = 0;
        for child in layer.children().into_iter().flatten() {
            if !child.is_layer() {
                self.placed += 1;
                if self.placed.saturating_mul(pages.len()) > MAX_PAIRS {
                    return None;
                }
                let drawn_by = art_pages.page_of(child).filter(|page| *page < pages.len());
                if let Some(page) = drawn_by.or_else(|| child.visual_bounds().and_then(|r| page_with_most(pages, r))) {
                    on = page;
                }
                self.drawn.get_mut(on)?.push(child.clone());
            } else if holds_art(child) {
                if undrawn(child, false) {
                    return None;
                }
                self.add(child, pages, art_pages)?;
            }
        }
        Some(())
    }
}

/// `object` with its boxes moved by `to_page`.
fn moved(object: &Object, to_page: Affine) -> Object {
    let place = |r: Option<Rect>| r.map(|r| to_page.transform_rect_bbox(r));
    Object {
        bounds: place(object.bounds),
        other_art: object.other_art,
        texts: object.texts.iter().map(|t| Text { letters: t.letters.clone(), region: place(t.region) }).collect(),
        unread_type: object.unread_type,
    }
}

/// Can `object` have art on `board`? An object whose place isn't known can.
fn may_reach(object: &Object, board: Rect) -> bool {
    let on_board = |r: Rect| {
        let r = r.inflate(REACH, REACH);
        r.x0 <= board.x1 && r.x1 >= board.x0 && r.y0 <= board.y1 && r.y1 >= board.y0
    };
    let mut places = object.bounds.into_iter().chain(object.texts.iter().filter_map(|t| t.region)).peekable();
    let unplaced = object.unread_type || object.texts.iter().any(|t| t.region.is_none()) || places.peek().is_none();
    unplaced || places.any(on_board)
}

/// Each page can visit every object and each of its texts.
fn too_many_page_visits(objects: &[Object], pages: usize) -> bool {
    let visits = objects.iter().fold(0usize, |sum, object| sum.saturating_add(1).saturating_add(object.texts.len()));
    visits.saturating_mul(pages) > MAX_PAIRS
}

/// What is left for matching the pages: pairs of objects, and text searches counted as by [`searched`].
struct Budget {
    pairs: usize,
    searched: usize,
}

impl Budget {
    /// Takes what matching `art` with `objects` needs. `None`, with nothing taken, when that is more than is
    /// left or more pairs than [`in_order`] matches.
    fn take(&mut self, art: &[Object], objects: &[Object]) -> Option<()> {
        let pairs = art.len().checked_mul(objects.len()).filter(|n| *n <= MAX_PAIRS)?;
        let left = (self.pairs.checked_sub(pairs)?, self.searched.checked_sub(searched(art, objects))?);
        (self.pairs, self.searched) = left;
        Some(())
    }
}

/// Put the art of `visible` on the layers of `data`, whose artboards `to_pages` move to the pages of
/// `visible`, one for each. `art_pages`: the page that drew each object of `visible`. `texts`: the text
/// document of that data. The art of a page over a quarter of
/// which doesn't lie on the objects of the layers there comes in on a layer named for the page, over the
/// others. Hidden layers may give their art to a hidden layer of `data` with the same name ([`put_undrawn`]).
/// A page past the pair or text matching budget keeps its own layer without being compared.
/// `None` leaves the layers of `visible` as they were when no page matches, a layer has no place, or the
/// work limit for all pages together is exceeded.
pub(super) fn put_pages_on_layers(
    visible: &mut Document,
    art_pages: &ArtPages,
    data: &Structure,
    texts: Option<&Texts>,
    to_pages: &[Affine],
) -> Option<OnLayers> {
    let pages: Vec<Rect> = visible.artboards.iter().map(|a| a.rect).collect();
    let PagesArt { drawn, undrawn_layers, .. } = PagesArt::of(&visible.layers, &pages, art_pages)?;
    let (entries, objects) = layers_read(data, texts, Affine::IDENTITY, false);
    if too_many_page_visits(&objects, pages.len()) {
        return None;
    }
    let mut pieces: Vec<Pieces> = objects.iter().map(|_| vec![]).collect();
    let mut unmatched = vec![];
    let mut page_of = HashMap::new();
    let mut budget = Budget { pairs: MAX_PAGE_PAIRS, searched: MAX_SEARCHED };
    for (i, ((art, to_page), board)) in drawn.into_iter().zip(to_pages).zip(&data.doc.artboards).enumerate() {
        if art.is_empty() {
            continue;
        }
        let (at, near): (Vec<usize>, Vec<Object>) =
            objects.iter().enumerate().filter(|(_, o)| may_reach(o, board.rect)).map(|(k, o)| (k, moved(o, *to_page))).unzip();
        let of_page: Vec<Object> = art.iter().map(|n| object_of(n, &|n| n.visual_bounds(), &mut |_| None, false)).collect();
        let Some(matched) = budget.take(&of_page, &near).and_then(|()| in_order(&of_page, &near)) else {
            unmatched.push((i, art));
            continue;
        };
        for (node, (place, fits)) in art.into_iter().zip(matched) {
            page_of.insert(node.id, i);
            pieces.get_mut(*at.get(place)?)?.push((node, fits.then_some(i)));
        }
    }
    if pieces.iter().all(Vec::is_empty) {
        return None;
    }
    let mut layers = filled(entries, &mut pieces.into_iter(), &mut || visible.alloc_id());
    let own = layers.len();
    let mut original_children = HashMap::new();
    for layer in undrawn_layers {
        put_undrawn(&mut layers, own, layer, &mut original_children)?;
    }
    let on_layers = OnLayers { left_empty: left_empty(&data.doc.layers, &layers, false), pages_apart: !unmatched.is_empty(), page_of };
    layers.extend(unmatched.into_iter().map(|(i, art)| page_layer(visible.alloc_id(), i, art)));
    if vectorcraft_doc::depth::nested_deeper(&layers, 1) {
        return None;
    }
    visible.layers = layers;
    Some(on_layers)
}

/// The layer of the art that the page at `index` draws, named and colored as the PDF import does it.
fn page_layer(id: NodeId, index: usize, art: Vec<Arc<Node>>) -> Arc<Node> {
    let color = u8::try_from(index % 27).unwrap_or_default();
    let mut layer = Node::layer(id, &format!("Page {}", index + 1), LayerColor::Preset(color));
    if let Some(children) = layer.children_mut() {
        *children = art;
    }
    Arc::new(layer)
}

/// `None` if `layer` shows, since moving it could change what covers its art. Put a plain hidden layer's
/// art on the only layer of its name among the first `own` of `layers` if that layer is hidden too.
/// Otherwise keep the hidden layer itself above the others.
fn put_undrawn(layers: &mut Vec<Arc<Node>>, own: usize, layer: Arc<Node>, original_children: &mut HashMap<NodeId, usize>) -> Option<()> {
    if layer.visible {
        return None;
    }
    let mut named = layers.iter_mut().take(own).filter(|l| l.is_layer() && l.name.is_some() && l.name == layer.name);
    if let (Some(own), None) = (named.next(), named.next())
        && !own.visible
        && is_plain(&layer)
    {
        merge_children(Arc::make_mut(own), &layer, original_children);
        return Some(());
    }
    layers.push(layer);
    Some(())
}

/// Give matching sublayers the PDF layer's art, using only the file's original sublayers.
fn merge_children(own: &mut Node, pdf: &Node, original_children: &mut HashMap<NodeId, usize>) {
    let id = own.id;
    let Some(children) = own.children_mut() else { return };
    let count = *original_children.entry(id).or_insert(children.len());
    for child in pdf.children().into_iter().flatten() {
        let mut named = children[..count].iter_mut().filter(|l| l.is_layer() && l.name.is_some() && l.name == child.name);
        if let (Some(own), None) = (named.next(), named.next())
            && is_plain(child)
        {
            merge_children(Arc::make_mut(own), child, original_children);
        } else {
            children.push(child.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(name: &str, objects: usize) -> Arc<Node> {
        let art = (0..objects).map(|_| Arc::new(Node::group(NodeId(9), vec![]))).collect();
        let mut layer = Node::layer(NodeId(1), name, LayerColor::Preset(0));
        *layer.children_mut().unwrap() = art;
        Arc::new(layer)
    }

    /// Objects are put on pages up to a limit on the pairs of an object and a page.
    #[test]
    fn too_many_objects_for_the_pages_are_not_placed() {
        let pages = vec![Rect::ZERO; MAX_PAIRS / 16];
        assert!(PagesArt::of(&[layer("Art", 16)], &pages, &ArtPages::default()).is_some());
        assert!(PagesArt::of(&[layer("Art", 17)], &pages, &ArtPages::default()).is_none());
    }

    /// A page with too many pairs to match takes nothing from what is left for the others.
    #[test]
    fn a_page_that_isnt_matched_takes_nothing_from_the_budget() {
        let objects = |n: usize| (0..n).map(|_| Object::default()).collect::<Vec<_>>();
        let mut budget = Budget { pairs: 8 * MAX_PAIRS, searched: 0 };
        assert!(budget.take(&objects(4001), &objects(4000)).is_none());
        assert_eq!(budget.pairs, 8 * MAX_PAIRS);
        assert!(budget.take(&objects(40), &objects(50)).is_some());
        assert_eq!(budget.pairs, 8 * MAX_PAIRS - 2000);
        budget.pairs = 1999;
        assert!(budget.take(&objects(40), &objects(50)).is_none());
        assert_eq!(budget.pairs, 1999);
    }

    /// An object without bounds follows the preceding object onto its page.
    #[test]
    fn an_object_without_bounds_stays_on_the_previous_objects_page() {
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0)];
        let shape = craft_geom::shapes::rectangle(Rect::new(130.0, 10.0, 140.0, 20.0));
        let mut layer = layer("Art", 1);
        let children = Arc::make_mut(&mut layer).children_mut().unwrap();
        children.insert(0, Arc::new(Node::path(NodeId(2), shape, Default::default())));
        let art = PagesArt::of(&[layer], &pages, &ArtPages::default()).unwrap();
        assert!(art.drawn[0].is_empty());
        assert_eq!(art.drawn[1].len(), 2);
    }

    /// An object that covers more of the next artboard than of its own goes to the page that drew it. One
    /// whose page isn't known goes to the page with most of it.
    #[test]
    fn an_object_goes_to_the_page_that_drew_it() {
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0)];
        let wide = craft_geom::shapes::rectangle(Rect::new(90.0, 30.0, 200.0, 70.0));
        let mut layer = layer("Art", 0);
        Arc::make_mut(&mut layer).children_mut().unwrap().push(Arc::new(Node::path(NodeId(2), wide, Default::default())));
        for (art_pages, on) in [(ArtPages::new(vec![NodeId(2), NodeId(3)], NodeId(4)), 0), (ArtPages::default(), 1)] {
            let art = PagesArt::of(std::slice::from_ref(&layer), &pages, &art_pages).unwrap();
            assert_eq!(art.drawn[on].len(), 1, "page {on}");
        }
    }

    /// A page's layer with art, or a second layer of a name that the file has once, scatters the layers. A
    /// name that the file has twice, a layer that it doesn't have and an empty page don't.
    #[test]
    fn layers_are_scattered_by_pages_and_copies() {
        let own = [layer("Unit", 1), layer("Unit", 1), layer("Cover", 1)];
        assert!(!scattered(&[layer("Unit", 1), layer("Unit", 1), layer("Cover", 1), layer("Other", 1), layer("Page 1", 0)], &own));
        assert!(scattered(&[layer("Unit", 1), layer("Page 1", 1)], &own));
        assert!(scattered(&[layer("Cover", 1), layer("Unit", 1), layer("Cover", 1)], &own));
        assert!(!scattered(&[layer("Page 1", 1)], &[layer("Page 1", 1)]), "the file's own layer of that name");
    }

    /// A clipping path or an opacity is a look of the layer. Whether it shows, prints or is locked isn't.
    #[test]
    fn a_layer_with_a_look_of_its_own_is_not_plain() {
        let changed = |change: fn(&mut Node)| {
            let mut layer = Node::clone(&layer("Unit", 1));
            change(&mut layer);
            is_plain(&layer)
        };
        assert!(changed(|l| (l.visible, l.locked) = (false, true)));
        assert!(!changed(|l| l.opacity = 0.5));
        assert!(!changed(|l| {
            if let NodeKind::Layer { clip, .. } = &mut l.kind {
                *clip = true;
            }
        }));
    }

    /// Hidden art fills a hidden layer or keeps its own layer.
    #[test]
    fn only_hidden_layers_accept_hidden_art() {
        let state = |visible: bool, objects: usize| {
            let mut layer = Node::clone(&layer("Unit", objects));
            layer.visible = visible;
            if let NodeKind::Layer { printable, .. } = &mut layer.kind {
                *printable = false;
            }
            Arc::new(layer)
        };
        let put = |own: bool, art: bool| {
            let mut layers = vec![state(own, 0)];
            put_undrawn(&mut layers, 1, state(art, 2), &mut HashMap::new())
                .map(|()| layers.iter().map(|l| (l.visible, l.children().map_or(0, Vec::len))).collect())
        };
        let mut layers = vec![];
        let mut original_children = HashMap::new();
        assert!(put_undrawn(&mut layers, 0, state(false, 1), &mut original_children).is_some());
        assert!(put_undrawn(&mut layers, 0, state(false, 2), &mut original_children).is_some());
        assert_eq!(layers.len(), 2, "two layers that the file doesn't have stay two");
        assert_eq!(put(false, false), Some(vec![(false, 2)]));
        assert_eq!(put(true, true), None);
        assert_eq!(put(true, false), Some(vec![(true, 0), (false, 2)]));
        assert_eq!(put(false, true), None);
    }

    /// Hidden art fills a matching sublayer and keeps each PDF-only sublayer.
    #[test]
    fn hidden_art_merges_into_the_files_sublayers() {
        let mut shared = Node::layer(NodeId(2), "Shared", LayerColor::Preset(0));
        (shared.visible, shared.locked) = (false, true);
        let hidden = |children| {
            let mut layer = Node::layer(NodeId(1), "Hidden", LayerColor::Preset(0));
            layer.visible = false;
            *layer.children_mut().unwrap() = children;
            Arc::new(layer)
        };
        let mut layers = vec![hidden(vec![Arc::new(shared.clone())])];
        let art = layer("Shared", 1);
        let extra = layer("Extra", 1);
        let other_extra = layer("Extra", 2);
        let pdf = hidden(vec![art.clone(), extra.clone(), other_extra.clone()]);
        assert_eq!(put_undrawn(&mut layers, 1, pdf, &mut HashMap::new()), Some(()));
        shared.children_mut().unwrap().clone_from(art.children().unwrap());
        assert_eq!(layers, [hidden(vec![Arc::new(shared), extra, other_extra])]);
    }

    #[test]
    fn text_regions_count_toward_the_page_work_limit() {
        let pages = 100_000;
        let text = Text { letters: Arc::from("Type"), region: Some(Rect::new(0.0, 0.0, 10.0, 10.0)) };
        let mut objects = [Object { texts: vec![text; MAX_PAIRS / pages], ..Object::default() }];
        assert!(too_many_page_visits(&objects, pages));
        objects[0].texts.clear();
        assert!(!too_many_page_visits(&objects, pages));
    }

    /// An object is matched on the pages that it lies on, and on every page while its place isn't known.
    #[test]
    fn an_object_may_reach_the_boards_it_lies_on() {
        let board = Rect::new(0.0, 0.0, 100.0, 100.0);
        let at = |x: f64| Object { bounds: Some(Rect::new(x, 10.0, x + 10.0, 20.0)), ..Object::default() };
        assert!(may_reach(&at(95.0), board) && !may_reach(&at(120.0), board));
        assert!(may_reach(&Object::default(), board));
        assert!(may_reach(&Object { unread_type: true, ..at(120.0) }, board));
    }
}
