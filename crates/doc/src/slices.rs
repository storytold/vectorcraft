//! Slices (Object → Slice): rectangles that cut the artwork into the pieces web output saves.
//!
//! User slices are rectangles of their own ([`Document::slices`]); object slices follow the
//! bounds of an object with [`Node::slice`] options; auto slices fill the rest of the slice region
//! (the artboards with Clip to Artboard on, else the art and the slices) and are never stored.
//! User slice ids come from the document's id counter, so a slice id never names an object and
//! one id list can hold both kinds (an object slice goes by its object's id).
//!
//! A layer can have an object slice too. It follows the art the layer shows, its sublayers' art
//! included: hidden objects and sublayers, guides and template sublayers, in groups too, add nothing
//! to it. A layer that is hidden, is a template, is inside such a layer or shows no art has no slice
//! area, and keeps its slice options.
//!
//! The slice of an object inside another object covers the object as that one draws it: a member of a
//! compound path or compound shape with the paint of the compound, a part of an envelope's contents
//! where the envelope draws it, and a source of a Repeat in all of its copies.
//!
//! Slices are numbered left to right, top to bottom, auto slices included.

use std::sync::Arc;

use craft_geom::Rect;
use serde::{Deserialize, Serialize};

use crate::marks::TrimMarks;
use crate::{Document, Node, NodeId, NodeKind, SymbolBoxes};

mod drawn;
use drawn::{Around, drawn_box};

/// Below this a slice edge or size is no edge or size (points).
const EPS: f64 = 1e-6;

/// Enums whose values have a stable key (params, JSON) and a label (dialogs).
macro_rules! keyed {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = ($key:literal, $label:literal)),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name {
            $($(#[$vm])* $v,)+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            /// The value params and JSON use (`noImage`).
            pub fn key(self) -> &'static str {
                match self {
                    $($name::$v => $key,)+
                }
            }
            /// The dialog label (`No Image`).
            pub fn label(self) -> &'static str {
                match self {
                    $($name::$v => $label,)+
                }
            }
            /// The value `s` names: its key or label in any case.
            pub fn parse(s: &str) -> Option<Self> {
                let s = s.trim();
                Self::ALL.iter().copied().find(|v| v.key().eq_ignore_ascii_case(s) || v.label().eq_ignore_ascii_case(s))
            }
        }
    };
}

keyed!(
    /// Slice Options → Slice Type: what web output puts in the slice's cell.
    SliceKind {
        /// The artwork as an image (with a link, alt text and a status message).
        #[default]
        Image = ("image", "Image"),
        /// An empty cell showing `text` (HTML allowed) on the background.
        NoImage = ("noImage", "No Image"),
        /// The text of the sliced type object as HTML (object slices of type only).
        HtmlText = ("htmlText", "HTML Text"),
    }
);

keyed!(
    /// Horizontal alignment of a No Image / HTML Text cell's text.
    CellAlign {
        #[default]
        Default = ("default", "Default"),
        Left = ("left", "Left"),
        Center = ("center", "Center"),
        Right = ("right", "Right"),
    }
);

keyed!(
    /// Vertical alignment of a No Image / HTML Text cell's text.
    CellVAlign {
        #[default]
        Default = ("default", "Default"),
        Top = ("top", "Top"),
        Middle = ("middle", "Middle"),
        Baseline = ("baseline", "Baseline"),
        Bottom = ("bottom", "Bottom"),
    }
);

/// Slice Options: how web output writes a slice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SliceOptions {
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub kind: SliceKind,
    /// The slice's file name in web output; empty: `<document>_<number>` ([`Document::slice_name`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Image: the link the slice's image opens.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// Image: the frame the link opens in (`_blank`, `_self`, `_parent`, `_top` or a name).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// Image: the browser's status message over the slice.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// Image: the alternative text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub alt: String,
    /// No Image: the text the cell shows (HTML allowed).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The cell's background: empty (none), `matte` or `#rrggbb`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub background: String,
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub h_align: CellAlign,
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub v_align: CellVAlign,
}

impl Node {
    /// The options of the object's slice for art that takes its place. `None` for an HTML Text slice,
    /// which writes the characters of the type object it is on.
    pub fn slice_for_art(&self) -> Option<Box<SliceOptions>> {
        self.extras().slice.as_ref().filter(|slice| slice.kind != SliceKind::HtmlText).cloned()
    }

    /// The object whose slice this object stands for: itself when it has slice options, or the object
    /// that has them in a group of just that object and the crop marks above it
    /// ([`TrimMarks::GROUP_NAME`]), which Expand Appearance makes of an object with Crop Marks. That
    /// slice covers the object without its marks. The object can be such a group itself.
    pub fn sliced(&self) -> Option<&Node> {
        let mut n = self;
        while n.extras().slice.is_none() {
            let NodeKind::Group { children, clip: false } = &n.kind else { return None };
            let [object, marks] = children.as_slice() else { return None };
            if !is_trim_marks_group(marks) {
                return None;
            }
            n = object;
        }
        Some(n)
    }
}

/// Is `n` a group of crop marks as [`TrimMarks::group`] makes it: unfilled paths under its name?
fn is_trim_marks_group(n: &Node) -> bool {
    let NodeKind::Group { children, clip: false } = &n.kind else { return false };
    n.name.as_deref() == Some(TrimMarks::GROUP_NAME)
        && !children.is_empty()
        && children.iter().all(|child| {
            matches!(child.kind, NodeKind::Path { .. }) && !child.appearance.items.iter().any(|item| item.is_fill() && !item.paint().is_none())
        })
}

/// A user slice: a rectangle drawn with the Slice tool or made by an Object → Slice command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    /// From the document's id counter (never an object's id).
    pub id: NodeId,
    pub rect: Rect,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub options: SliceOptions,
}

/// Where a slice comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SliceSource {
    /// A [`Slice`] of the document.
    User,
    /// The bounds of an object with slice options.
    Object,
    /// Generated over what no other slice covers.
    Auto,
}

impl SliceSource {
    pub fn key(self) -> &'static str {
        match self {
            SliceSource::User => "user",
            SliceSource::Object => "object",
            SliceSource::Auto => "auto",
        }
    }
}

/// One slice as laid out: its id (none for auto slices), source, rectangle (clipped to the
/// artboards with Clip to Artboard on) and number (1-based).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceArea {
    pub id: Option<NodeId>,
    pub source: SliceSource,
    pub rect: Rect,
    pub number: usize,
}

/// A rectangle with a size and finite coordinates.
pub fn valid_rect(r: Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()) && r.width() > EPS && r.height() > EPS
}

/// The box an object slice of `n` covers, `around` being the objects it is in, outermost first: the
/// visual bounds of `n` as those draw it ([`drawn_box`]), and for a layer those of the art it shows
/// (see the module docs). A clipping layer is measured by its clipping path, as its bounds are, and a
/// symbol instance by its symbol's art.
fn sliced_box(n: &Arc<Node>, around: &[Around], symbols: &SymbolBoxes) -> Option<Rect> {
    match n.is_layer().then(|| shown_art(n)).flatten() {
        Some(shown) => shown.visual_bounds_with(symbols),
        None => drawn_box(n, around, symbols),
    }
}

/// `n`, a layer or group that doesn't clip or an Intertwine group, without the hidden objects, guides
/// and template layers in it and in such layers and groups in it, or `None` when it holds none of them
/// or is anything else. A Shaper group keeps its original shapes first, so it stays as it is.
fn shown_art(n: &Node) -> Option<Node> {
    let children = match &n.kind {
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Intertwine { children } => children,
        NodeKind::Group { children, clip: false } if n.extras().shaper.is_none() => children,
        _ => return None,
    };
    let mut kept = Vec::with_capacity(children.len());
    let mut changed = false;
    for c in n.drawn_children().filter(|c| !c.is_guide() && !c.is_template()) {
        if let Some(shown) = shown_art(c) {
            changed = true;
            kept.push(Arc::new(shown));
        } else {
            kept.push(c.clone());
        }
    }
    if !changed && kept.len() == children.len() {
        return None;
    }
    let mut out = n.clone();
    *out.children_mut()? = kept;
    Some(out)
}

impl Document {
    /// The user slice `id`.
    pub fn slice(&self, id: NodeId) -> Option<&Slice> {
        self.slices.iter().find(|s| s.id == id)
    }
    pub fn slice_mut(&mut self, id: NodeId) -> Option<&mut Slice> {
        self.slices.iter_mut().find(|s| s.id == id)
    }
    /// Is `id` a user slice or an object with slice options?
    pub fn is_slice(&self, id: NodeId) -> bool {
        self.slice(id).is_some() || self.node(id).is_some_and(|n| n.extras().slice.is_some())
    }
    /// The slice that `id` stands for: a user slice, an object with slice options, or the object in a
    /// group with its crop marks ([`Node::sliced`]).
    pub fn slice_named(&self, id: NodeId) -> Option<NodeId> {
        if self.slice(id).is_some() { Some(id) } else { self.node(id)?.sliced().map(|n| n.id) }
    }
    /// The outermost group of object slice `id` and its crop marks, which stands for the slice
    /// ([`Node::sliced`]).
    pub fn slice_group(&self, id: NodeId) -> Option<NodeId> {
        let around = self.ancestry(id)?;
        let stands = |group: &&NodeId| self.node(**group).and_then(Node::sliced).is_some_and(|n| n.id == id);
        around.iter().rev().skip(1).take_while(stands).last().copied()
    }
    /// The object that moves when object slice `id` is moved: [`Document::slice_group`], or else the object
    /// itself. When the object is inside `isolation` (the isolated object) or is that object, nothing
    /// around the isolated object moves. A user slice moves alone.
    pub fn slice_mover(&self, id: NodeId, isolation: Option<NodeId>) -> NodeId {
        let Some(group) = self.slice_group(id) else { return id };
        let around = self.ancestry(id).unwrap_or_default();
        let at = |id: NodeId| around.iter().position(|a| *a == id);
        match isolation.and_then(|iso| Some((iso, at(iso)?))) {
            Some((iso, place)) if at(group).is_some_and(|group| group < place) => iso,
            _ => group,
        }
    }
    /// The options of slice `id` (user or object).
    pub fn slice_options(&self, id: NodeId) -> Option<&SliceOptions> {
        match self.slice(id) {
            Some(s) => Some(&s.options),
            None => self.node(id)?.extras().slice.as_deref(),
        }
    }
    /// The rectangle of slice `id` before clipping: a user slice's own, an object slice's object's
    /// visual bounds as the objects it is in draw it, and a sliced layer's shown art's (`None` when it
    /// has no slice area, see the module docs).
    pub fn slice_bounds(&self, id: NodeId) -> Option<Rect> {
        if let Some(s) = self.slice(id) {
            return Some(s.rect);
        }
        let path = self.index_path(id)?;
        let mut nodes = &self.layers;
        let mut around = Vec::with_capacity(path.len());
        for step in path.windows(2) {
            let [at, next] = step else { return None };
            let node = nodes.get(*at)?;
            around.push(Around::new(node, *next));
            nodes = node.children()?;
        }
        let n = nodes.get(*path.last()?).filter(|n| n.extras().slice.is_some())?;
        let shown = |n: &Node| n.visible && !n.is_template();
        if n.is_layer() && !(shown(n) && around.iter().all(|a| shown(a.node))) {
            return None;
        }
        sliced_box(n, &around, &self.kept_symbol_boxes())
    }
    /// The visible objects with slice options and their visual bounds as the objects they are in draw
    /// them, in paint order, with symbol instances measured by their symbol's art. A layer comes with
    /// the box of the art it shows, and an object without a slice area is left out (see the module
    /// docs).
    pub fn object_slices(&self) -> Vec<(NodeId, Rect)> {
        /// `template`: the nodes are in a template layer. `around`: the objects they are in.
        fn walk<'a>(nodes: &'a [Arc<Node>], template: bool, around: &mut Vec<Around<'a>>, symbols: &SymbolBoxes, out: &mut Vec<(NodeId, Rect)>) {
            for (i, n) in nodes.iter().enumerate().filter(|(_, n)| n.visible) {
                if let Some(parent) = around.last_mut() {
                    parent.child = i;
                }
                let template = template || n.is_template();
                if n.extras().slice.is_some()
                    && !(template && n.is_layer())
                    && let Some(b) = sliced_box(n, around, symbols)
                {
                    out.push((n.id, b));
                }
                if let Some(ch) = n.children() {
                    around.push(Around::new(n, 0));
                    walk(ch, template, around, symbols, out);
                    around.pop();
                }
            }
        }
        let mut out = vec![];
        walk(&self.layers, false, &mut vec![], &self.kept_symbol_boxes(), &mut out);
        out
    }
    /// Every slice id: the user slices, then the object slices.
    pub fn slice_ids(&self) -> Vec<NodeId> {
        self.slices.iter().map(|s| s.id).chain(self.object_slices().into_iter().map(|(id, _)| id)).collect()
    }
    /// The box Clip to Artboard clips slices to: the artboards' bounds.
    pub fn slice_clip(&self) -> Option<Rect> {
        self.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b))
    }
    /// A slice's rectangle as laid out: clipped to [`Self::slice_clip`] when Clip to Artboard is on;
    /// one wholly outside stays as it is.
    fn laid_out(&self) -> impl Fn(Rect) -> Rect + use<> {
        let clip = self.slices_clip_to_artboard.then(|| self.slice_clip()).flatten();
        move |r| clip.map(|c| c.intersect(r)).filter(|c| valid_rect(*c)).unwrap_or(r)
    }
    /// The user slices with their rectangles as laid out, which is how the canvas draws them.
    pub fn user_slices_laid_out(&self) -> impl Iterator<Item = (NodeId, Rect)> + '_ {
        let laid_out = self.laid_out();
        self.slices.iter().map(move |s| (s.id, laid_out(s.rect)))
    }
    /// The user and object slices with their rectangles as laid out.
    fn cut_slices(&self) -> Vec<(NodeId, SliceSource, Rect)> {
        let laid_out = self.laid_out();
        let users = self.user_slices_laid_out().map(|(id, r)| (id, SliceSource::User, r));
        let objects = self.object_slices().into_iter().map(|(id, r)| (id, SliceSource::Object, laid_out(r)));
        users.chain(objects).collect()
    }
    /// The slices as laid out, numbered left to right, top to bottom: the user and object slices
    /// and the auto slices filling the rest of the region (the artboards with Clip to Artboard on,
    /// else the art and the slices). Empty while the document has no user or object slice.
    ///
    /// `art` measures what the document's art draws, brush art and effects included, which this crate
    /// can't: `vectorcraft_render::encode::slice_layout` passes the measure web output uses. It is
    /// called only when the art sets the region, and it does not move the user and object slices.
    pub fn slice_layout(&self, art: impl FnOnce(&Document) -> Option<Rect>) -> Vec<SliceArea> {
        let cut = self.cut_slices();
        if cut.is_empty() {
            return vec![];
        }
        let region = if self.slices_clip_to_artboard { self.slice_clip() } else { None }
            .or_else(|| cut.iter().fold(art(self), |acc, (_, _, r)| craft_geom::union_opt(acc, Some(*r))));
        let rects: Vec<Rect> = cut.iter().map(|(_, _, r)| *r).collect();
        let autos = region.map(|g| auto_slices(g, &rects)).unwrap_or_default();
        let mut out: Vec<SliceArea> = cut
            .into_iter()
            .map(|(id, source, rect)| SliceArea { id: Some(id), source, rect, number: 0 })
            .chain(autos.into_iter().map(|rect| SliceArea { id: None, source: SliceSource::Auto, rect, number: 0 }))
            .collect();
        out.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0).then(a.rect.x0.total_cmp(&b.rect.x0)));
        for (i, a) in out.iter_mut().enumerate() {
            a.number = i + 1;
        }
        out
    }
    /// The name web output gives slice `area`: its options' name, else `<document>_<number>`
    /// (two digits at least, `Untitled-1_03`), where `document` is the document's name without a
    /// file extension.
    pub fn slice_name(&self, area: &SliceArea, document: &str) -> String {
        match area.id.and_then(|id| self.slice_options(id)).filter(|o| !o.name.is_empty()) {
            Some(o) => o.name.clone(),
            None => format!("{document}_{:02}", area.number),
        }
    }
}

/// The auto slices of `region`: rectangles covering what none of `cut` covers, without
/// overlapping each other or `cut`. The region is cut into rows at every slice's top and bottom;
/// each row's uncovered spans become slices, and a span continuing the one above it (same left and
/// right) extends it.
pub fn auto_slices(region: Rect, cut: &[Rect]) -> Vec<Rect> {
    if !valid_rect(region) {
        return vec![];
    }
    let inside: Vec<Rect> = cut.iter().map(|r| region.intersect(*r)).filter(|r| valid_rect(*r)).collect();
    // Every band scans every cut: past a bound the layout is refused, not truncated.
    if inside.len() > MAX_AUTO_CUTS {
        return vec![];
    }
    let mut ys: Vec<f64> = inside.iter().flat_map(|r| [r.y0, r.y1]).chain([region.y0, region.y1]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() <= EPS);
    let (mut open, mut done): (Vec<Rect>, Vec<Rect>) = (vec![], vec![]);
    for band in ys.windows(2) {
        let [y0, y1] = [band[0], band[1]];
        let mid = (y0 + y1) / 2.0;
        let mut spans: Vec<(f64, f64)> = inside.iter().filter(|r| r.y0 < mid && mid < r.y1).map(|r| (r.x0, r.x1)).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        // The uncovered spans of this row.
        let mut free = vec![];
        let mut x = region.x0;
        for (a, b) in spans {
            if a - x > EPS {
                free.push((x, a));
            }
            x = x.max(b);
        }
        if region.x1 - x > EPS {
            free.push((x, region.x1));
        }
        // Spans continuing an open slice extend it; the others close. The open slices are in
        // left-to-right order and do not overlap, so the one a span continues is found by its
        // left edge, not by looking at every open slice for every span.
        let mut next = Vec::with_capacity(free.len());
        let mut continued = vec![false; open.len()];
        let mut count = done.len() + open.len();
        for (a, b) in free {
            let from = open.partition_point(|r: &Rect| r.x0 < a - EPS);
            let found = (from..open.len())
                .take_while(|&i| open[i].x0 <= a + EPS)
                .find(|&i| !continued[i] && (open[i].x1 - b).abs() <= EPS && (open[i].x0 - a).abs() <= EPS);
            match found {
                Some(i) => {
                    continued[i] = true;
                    let mut r = open[i];
                    r.y1 = y1;
                    next.push(r);
                }
                None if count < MAX_AUTO_SLICES => {
                    next.push(Rect::new(a, y0, b, y1));
                    count += 1;
                }
                None => continue,
            }
        }
        done.extend(open.iter().zip(&continued).filter(|(_, c)| !**c).map(|(r, _)| *r));
        open = next;
        // Crossing strips make a cell of every crossing: the layout stops, short, past a bound.
        if count >= MAX_AUTO_SLICES {
            break;
        }
    }
    done.append(&mut open);
    done.truncate(MAX_AUTO_SLICES);
    done
}

/// The most slices automatic layout makes.
const MAX_AUTO_SLICES: usize = 10_000;

/// The most cut rectangles automatic layout works through.
const MAX_AUTO_CUTS: usize = 2_000;
