//! What the art that a filter runs on really draws: its members, the art of its symbols, patterns and
//! brushes, its inline graphics and its opacity masks. A brush tile, a pattern or an inline graphic
//! that is named but not drawn is left out. The Feather and the Inner Glow choose their filters by it.

use super::glow::written_opacity;
use super::nodes::{item_paints, node_appearances};
use super::{AppearanceItem, Arc, CharStyle, HashMap, Node, NodeId, NodeKind, Paint, PathData, Writer};
use std::cell::RefCell;
use vectorcraft_doc::{Appearance, StandIn};

/// How deep opacity masks may sit in one another's art to be looked at.
const MAX_MASK_NEST: u32 = 8;

/// Where the art that a [`DrawnSearch`] looks at lies.
#[derive(Clone, Copy, Default)]
pub(super) struct DrawnPlace {
    /// How many pattern tiles it is in.
    pub(super) patterns: u32,
    /// How many opacity masks it is in.
    masks: u32,
    /// Whether it is in a brush tile, whose strokes are drawn without brushes of their own.
    pub(super) in_brush: bool,
}

impl DrawnPlace {
    pub(super) fn in_mask(self) -> bool {
        self.masks > 0
    }
}

/// Shared art that a [`DrawnSearch`] looked at, by whether it is in a brush tile and in a mask.
#[derive(PartialEq, Eq, Hash)]
enum SharedArt {
    Pattern(String, bool, bool),
    /// By the address of the mask's art.
    Mask(usize, bool),
}

/// A search for a drawn object that `found` takes ([`Writer::draws`]).
pub(super) struct DrawnSearch<'a> {
    found: &'a dyn Fn(&Node, DrawnPlace) -> bool,
    /// The shared art looked at, with the pattern and mask depth it was looked at in. Deeper down it
    /// draws nothing more.
    seen: RefCell<HashMap<SharedArt, (u32, u32)>>,
    /// The mask art in `seen`, held so that its address isn't given to other art.
    held: RefCell<Vec<Arc<Node>>>,
}

impl<'a> DrawnSearch<'a> {
    pub(super) fn new(found: &'a dyn Fn(&Node, DrawnPlace) -> bool) -> Self {
        Self { found, seen: RefCell::default(), held: RefCell::default() }
    }

    /// Whether `art` is yet to be looked at as shallow as `at`.
    fn enters(&self, art: SharedArt, at: DrawnPlace) -> bool {
        let mut seen = self.seen.borrow_mut();
        let before = seen.entry(art).or_insert((u32::MAX, u32::MAX));
        if before.0 <= at.patterns && before.1 <= at.masks {
            return false;
        }
        *before = (at.patterns, at.masks);
        true
    }
}

/// The paints that characters in `style` are drawn with.
fn character_paints(style: &CharStyle) -> impl Iterator<Item = &Paint> {
    [Some(&style.fill), style.has_stroke().then_some(&style.stroke)].into_iter().flatten()
}

impl Writer<'_> {
    /// The styles that `wanted` takes of the characters of `n` that are written: not of those past the
    /// end of its frame or path. The type is laid out only when `wanted` takes one.
    pub(super) fn drawn_styles<'n>(&self, n: &'n Node, wanted: impl Fn(&CharStyle) -> bool) -> Vec<&'n CharStyle> {
        let NodeKind::Text(t) = &n.kind else { return vec![] };
        let mut styles: Vec<_> =
            t.runs.iter().enumerate().filter(|(_, r)| r.inline.is_none() && wanted(&r.style)).map(|(i, r)| (i, &r.style)).collect();
        if !styles.is_empty() {
            let drawn = self.drawn_runs(n.id, t).characters;
            styles.retain(|(i, _)| drawn.contains(i));
        }
        styles.into_iter().map(|(_, style)| style).collect()
    }

    /// Is `found` true of `n`, a member of it, or anything they draw with?
    pub(super) fn draws(&self, n: &Node, found: &dyn Fn(&Node, DrawnPlace) -> bool) -> bool {
        self.draws_in(n, DrawnPlace::default(), &DrawnSearch::new(found))
    }

    fn draws_in(&self, art: &Node, at: DrawnPlace, search: &DrawnSearch) -> bool {
        self.holds_painted(&[art], |n| {
            (search.found)(n, at)
                || self.mask_draws(n, at, search)
                || node_appearances(n)
                    .flat_map(|ap| ap.items.iter())
                    .filter(|i| item_paints(i) && written_opacity(i.opacity()) > 0.0)
                    .any(|i| self.paint_draws(n, i, at, search))
                || self
                    .drawn_styles(n, |style| character_paints(style).any(|paint| matches!(paint, Paint::Pattern { .. })))
                    .into_iter()
                    .flat_map(character_paints)
                    .any(|paint| self.pattern_draws(paint, at, search))
        })
    }

    /// [`Self::draws`] for the art of the opacity mask of `n`.
    fn mask_draws(&self, n: &Node, at: DrawnPlace, search: &DrawnSearch) -> bool {
        let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) else { return false };
        let inside = DrawnPlace { masks: at.masks + 1, ..at };
        if inside.masks > MAX_MASK_NEST || !search.enters(SharedArt::Mask(Arc::as_ptr(&mask.art) as usize, at.in_brush), inside) {
            return false;
        }
        search.held.borrow_mut().push(mask.art.clone());
        self.draws_in(&mask.drawn_art(), inside, search)
    }

    /// [`Self::draws`] for the art that the fill or stroke `i` of `n`, at `at`, paints with: the tiles
    /// its brush draws, else its pattern. Brush art leaves out the paint of its stroke.
    pub(super) fn paint_draws(&self, n: &Node, i: &AppearanceItem, at: DrawnPlace, search: &DrawnSearch) -> bool {
        if let AppearanceItem::Stroke(s) = i
            && !at.in_brush
            && let Some(brush) = self.brushes.stroke(self.doc, s).filter(|b| b.has_art())
        {
            return self.brush_art_matches(n, s, &brush, |tile| self.draws_in(tile, DrawnPlace { in_brush: true, ..at }, search));
        }
        self.pattern_draws(i.paint(), at, search)
    }

    /// The one paint that `paint`, a pattern drawn `at`, is written as ([`Self::written_stand_in`]).
    /// `None` for other paints and for a pattern written as its tiles.
    pub(super) fn pattern_stand_in(&self, paint: &Paint, at: DrawnPlace) -> Option<StandIn> {
        let Paint::Pattern { pattern, xf } = paint else { return None };
        self.written_stand_in(self.doc.pattern(pattern)?, *xf, at)
    }

    /// [`Self::draws`] for the tile of a pattern `paint`, or for the one paint it is written as.
    fn pattern_draws(&self, paint: &Paint, at: DrawnPlace, search: &DrawnSearch) -> bool {
        let Paint::Pattern { pattern, .. } = paint else { return false };
        let Some(def) = self.doc.pattern(pattern) else { return false };
        if let Some(found) = self.pattern_stand_in(paint, at) {
            if found.paint.is_none() || written_opacity(found.opacity) <= 0.0 {
                return false;
            }
            let mut one = Node::path(NodeId(0), PathData::default(), Appearance::basic(found.paint, Paint::None, 0.0));
            one.opacity = found.opacity;
            return (search.found)(&one, at);
        }
        let inside = DrawnPlace { patterns: at.patterns + 1, ..at };
        search.enters(SharedArt::Pattern(pattern.clone(), at.in_brush, at.in_mask()), inside)
            && def.art.iter().any(|tile| self.draws_in(tile, inside, search))
    }
}
