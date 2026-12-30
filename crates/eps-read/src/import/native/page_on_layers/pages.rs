//! The art of a PDF part of several pages put on the layers of the file's editing data. Each page is
//! matched on its own, with the objects that lie on its artboard.

use std::collections::HashMap;

use vectorcraft_doc::LayerColor;

use super::super::layers::page_with_most;
use super::{
    Affine, Arc, Document, MAX_PAIRS, MAX_SEARCHED, Node, NodeId, NodeKind, Object, OnLayers, Pieces, REACH, Rect, Structure, Text, Texts, filled,
    holds_art, in_order, is_page_layer, layers_read, left_empty, object_of, searched, undrawn,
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
}

impl PagesArt {
    /// The art of `layers`, on pages with the boxes `pages`. `None` when a layer that shows has a look of
    /// its own, or holds one that doesn't show.
    fn of(layers: &[Arc<Node>], pages: &[Rect]) -> Option<Self> {
        let mut art = Self { drawn: vec![vec![]; pages.len()], undrawn_layers: vec![] };
        for layer in layers.iter().filter(|l| holds_art(l)) {
            if undrawn(layer, false) {
                art.undrawn_layers.push(layer.clone());
                continue;
            }
            art.add(layer, pages)?;
        }
        Some(art)
    }

    /// Adds each object of `layer` to the page that it lies on.
    fn add(&mut self, layer: &Node, pages: &[Rect]) -> Option<()> {
        if !is_plain(layer) {
            return None;
        }
        for child in layer.children().into_iter().flatten() {
            if !child.is_layer() {
                let on = child.visual_bounds().and_then(|r| page_with_most(pages, r)).unwrap_or(0);
                self.drawn.get_mut(on)?.push(child.clone());
            } else if holds_art(child) {
                if undrawn(child, false) {
                    return None;
                }
                self.add(child, pages)?;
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

/// Put the art of `visible` on the layers of `data`, whose artboards `to_pages` move to the pages of
/// `visible`, one for each. `texts`: the text document of that data. The art of a page over a quarter of
/// which doesn't lie on the objects of the layers there comes in on a layer named for the page, over the
/// others. Hidden layers may give their art to a hidden layer of `data` with the same name ([`put_undrawn`]).
/// `None` leaves the layers of `visible` as they were when no page matches, a layer has no place, or the
/// work limit is exceeded.
pub(super) fn put_pages_on_layers(visible: &mut Document, data: &Structure, texts: Option<&Texts>, to_pages: &[Affine]) -> Option<OnLayers> {
    let pages: Vec<Rect> = visible.artboards.iter().map(|a| a.rect).collect();
    let PagesArt { drawn, undrawn_layers } = PagesArt::of(&visible.layers, &pages)?;
    let (entries, objects) = layers_read(data, texts, Affine::IDENTITY, false);
    if too_many_page_visits(&objects, pages.len()) {
        return None;
    }
    let mut pieces: Vec<Pieces> = objects.iter().map(|_| vec![]).collect();
    let mut unmatched = vec![];
    let (mut pairs_left, mut search_left) = (MAX_PAGE_PAIRS, MAX_SEARCHED);
    for (i, ((art, to_page), board)) in drawn.into_iter().zip(to_pages).zip(&data.doc.artboards).enumerate() {
        if art.is_empty() {
            continue;
        }
        let (at, near): (Vec<usize>, Vec<Object>) =
            objects.iter().enumerate().filter(|(_, o)| may_reach(o, board.rect)).map(|(k, o)| (k, moved(o, *to_page))).unzip();
        let of_page: Vec<Object> = art.iter().map(|n| object_of(n, &|n| n.visual_bounds(), &mut |_| None, false)).collect();
        let left = pairs_left.checked_sub(of_page.len().saturating_mul(near.len())).zip(search_left.checked_sub(searched(&of_page, &near)));
        let matched = left.and_then(|left| {
            (pairs_left, search_left) = left;
            in_order(&of_page, &near)
        });
        let Some(matched) = matched else {
            unmatched.push((i, art));
            continue;
        };
        for (node, (place, fits)) in art.into_iter().zip(matched) {
            pieces.get_mut(*at.get(place)?)?.push((node, fits.then_some(i)));
        }
    }
    if pieces.iter().all(Vec::is_empty) {
        return None;
    }
    let mut layers = filled(entries, &mut pieces.into_iter(), &mut || visible.alloc_id());
    let own = layers.len();
    for layer in undrawn_layers {
        put_undrawn(&mut layers, own, layer)?;
    }
    let on_layers = OnLayers { left_empty: left_empty(&data.doc.layers, &layers, false), pages_apart: !unmatched.is_empty() };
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
fn put_undrawn(layers: &mut Vec<Arc<Node>>, own: usize, layer: Arc<Node>) -> Option<()> {
    if layer.visible {
        return None;
    }
    let mut named = layers.iter_mut().take(own).filter(|l| l.name.is_some() && l.name == layer.name);
    if let (Some(own), None) = (named.next(), named.next())
        && !own.visible
        && is_plain(&layer)
        && let Some(children) = Arc::make_mut(own).children_mut()
    {
        children.extend(layer.children().into_iter().flatten().cloned());
        return Some(());
    }
    layers.push(layer);
    Some(())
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
            put_undrawn(&mut layers, 1, state(art, 2)).map(|()| layers.iter().map(|l| (l.visible, l.children().map_or(0, Vec::len))).collect())
        };
        let mut layers = vec![];
        assert!(put_undrawn(&mut layers, 0, state(false, 1)).is_some() && put_undrawn(&mut layers, 0, state(false, 2)).is_some());
        assert_eq!(layers.len(), 2, "two layers that the file doesn't have stay two");
        assert_eq!(put(false, false), Some(vec![(false, 2)]));
        assert_eq!(put(true, true), None);
        assert_eq!(put(true, false), Some(vec![(true, 0), (false, 2)]));
        assert_eq!(put(false, true), None);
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
