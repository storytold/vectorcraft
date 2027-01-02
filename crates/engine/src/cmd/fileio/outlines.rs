//! Type as outlines in all the art of a document that is opened or placed with its type as outlines
//! ([`super::load::outlined_if_asked`]): the objects of the layers, the art of opacity masks, and
//! the definitions of symbols, graph designs, patterns and brushes.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::Value;
use vectorcraft_brush::{Brush, BrushKind, DOC_KEY, Scatter, update_entry, update_entry_with_copy};
use vectorcraft_color::Paint;
use vectorcraft_doc::live::is_live;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{AppearanceItem, Document, GraphDesign, Node, NodeId, NodeKind, PatternDef, RepeatKind, TextKind, symbol_overrides};
use vectorcraft_render::effects;

use crate::cmd::effectcmd::has_seeded_frame;
use crate::cmd::flatten::{
    Clips, LayersShow, LiveClipWork, clips_by, holds_graphics, in_clipping_path, needs_graphics_art, outline_text_in_place, painted_clipping_piece,
    painted_piece_holder,
};
use crate::cmd::graph::holds_total;

/// The paths, in a symbol's art, of the objects that an instance changes, each with whether one
/// changes the object's fill or stroke, which type takes as the paint of its characters.
type Paths = HashMap<Vec<u32>, bool>;

/// What the type of one document became.
#[derive(Default)]
pub(super) struct TypeOutliner {
    /// The work left for the regions of live objects in clipping paths, shared by all the art.
    work: LiveClipWork,
    /// Type stays in a live object of a clipping path that makes too many objects.
    too_many: bool,
    /// Type stays that would draw another way with its outlines.
    held: bool,
    /// The symbols whose art has random effects, which are seeded by the ids of its objects.
    random: HashSet<String>,
    /// Whether type that needs the art of its inline graphics ([`needs_graphics_art`]) passed the limit
    /// on that art: type that does not show, and type that does. The rest of it then stays type, and
    /// the objects left go to other type.
    past_limit: [bool; 2],
}

/// How the art of a layer, a mask or a definition is used, which tells the type in it that would draw
/// another way as outlines.
#[derive(Clone, Copy, Default)]
struct Use<'a> {
    /// The art is on the page: in a layer, or in an opacity mask there. The inline graphics of type
    /// in definitions stay with the type.
    on_page: bool,
    /// The art is in the opacity mask of an object that is hidden or draws nothing at 0% opacity, or in
    /// one that is disabled, so it does not show.
    hidden: bool,
    /// The art is a member of a knockout group, or of a page that is one, so at 0% opacity it still
    /// removes the art below it.
    knocks_out: bool,
    /// The art is in a Blend, whose steps can draw art that is at 0% opacity in a key.
    blended: bool,
    /// The objects of a symbol's art that an instance changes.
    parts: Option<&'a Paths>,
    /// The art is drawn away from where it is stored: the pattern tiles of characters go with the
    /// type, and those of its outlines stay on the page.
    moved: bool,
    /// The art is drawn at other sizes: character strokes scale with the type, and the strokes of
    /// its outlines keep their weight.
    scaled: bool,
    /// The art is a graph design, whose type can hold the value of a column.
    totals: bool,
}

/// What an object is in.
#[derive(Clone, Copy, Default)]
struct Around {
    /// The outermost Blend or live Repeat with no fixed axis, which places its copies or steps by the
    /// box of the type.
    copies: Option<NodeId>,
    /// A Mirror Repeat, whose copy takes the pattern tiles of type along and not those of outlines, and
    /// mirrors the art of inline graphics before their effects in type and after them in outlines.
    mirrored: bool,
    /// An envelope, which bends the strokes and pattern tiles of outlines and not those of type.
    bent: bool,
    /// The outermost envelope or Mirror Repeat.
    reshaped: Option<NodeId>,
    /// The outermost object whose gradient or effects fit the box of its members, or whose fill or
    /// stroke has an effect.
    fitted: Option<NodeId>,
    /// An object with a fill or stroke, which paints the letters of type, and of outlines all the art.
    painted: bool,
    /// A compound shape or an object with a Pathfinder effect, which can join type with its inline graphics
    /// to one shape in the style of the letters, and outlines in that of the art in front.
    combined: bool,
    /// An object with a 3D effect, which paints all the characters of type like the first ones and
    /// each piece of its outlines by itself.
    solid: bool,
}

/// An object of type in some art.
struct Type {
    id: NodeId,
    /// [`Around::copies`].
    copies: Option<NodeId>,
    /// [`Around::fitted`].
    fitted: Option<NodeId>,
    /// [`Around::reshaped`].
    reshaped: Option<NodeId>,
    /// It has shape effects or is on a perspective plane, which its region in a clipping path holds.
    shaped: bool,
    /// Its character strokes, pattern paints or inline graphics would draw another way as outlines.
    repaints: bool,
    /// It would draw another way as outlines, wherever it stands: it [`Self::repaints`], or for another
    /// reason.
    differs: bool,
    /// It holds the total of a column design.
    total: bool,
}

/// Type with inline graphics that [`TypeOutliner::outline`] left as type.
struct Stayed {
    id: NodeId,
    /// Whether the copies of what it paints that stayed show ([`LiveClipWork::separated_graphics_stay`]).
    copies_show: Option<bool>,
    /// The objects left for inline graphics then ([`LiveClipWork::graphics_budget`]).
    left: [u64; 2],
}

/// Type that stays type past the limit on inline graphics ([`TypeOutliner::limited`]).
struct Limited {
    /// Whether it depends on inline graphics of type that does not show, and of type that does
    /// ([`TypeOutliner::past_limit`]).
    graphics: [bool; 2],
    /// The group or layer that it clips with the rest of a painted story.
    story: Option<NodeId>,
}

impl TypeOutliner {
    /// An outliner with `shown` objects left for the inline graphics of type that shows, and `hidden`
    /// for those of the other type.
    #[cfg(test)]
    pub(super) fn with_graphics(shown: u64, hidden: u64) -> Self {
        let work = LiveClipWork::default();
        work.set_graphics_budget([hidden, shown]);
        Self { work, ..Self::default() }
    }

    /// Make outlines of the type of `doc`: in the layers, in the opacity masks there, and once in
    /// each definition, however many objects use it. Type that would draw another way as outlines stays
    /// type.
    pub(super) fn document(&mut self, doc: &mut Document) {
        self.random = random_symbols(doc);
        let page = Use { on_page: true, ..Use::default() };
        let threads = doc.text_threads.clone();
        self.layers(doc, &threads, page);
        let on_page = doc.layers_in_knockout_page();
        let mut layers = std::mem::take(&mut doc.layers);
        for layer in &mut layers {
            let used = Use { hidden: !layer.visible, knocks_out: on_page(layer.id), ..page };
            self.masks(doc, layer, used);
        }
        doc.layers = layers;
        self.definitions(doc);
    }

    /// Make outlines of the type in the layers of `doc` that can be ([`Self::convertible`]), opacity
    /// masks left out. A layer here can also be the art of an opacity mask or a definition
    /// ([`Self::objects`]). `threads` are the stories of that type.
    fn layers(&mut self, doc: &mut Document, threads: &[Vec<NodeId>], used: Use) {
        // Settled for all the type first: outlining some of it can replace the objects around it.
        let repeated = repeated_ids(&doc.layers);
        let mut texts: Vec<NodeId> = doc.layers.iter().flat_map(|layer| self.convertible(doc, layer, used, &repeated)).collect();
        self.keep_repeated(doc, &repeated, &mut texts);
        // Each pass below starts with these layers.
        let clipping = Regions::of(&doc.layers);
        self.keep_regions(&clipping, &mut texts);
        let limited = self.limited(doc, &texts);
        // Such type can be area type that other type shapes a text wrap for, or a frame of a story, so it
        // goes first. When some of it stays type, the pass starts again without it. Once the limit for the
        // type that shows is passed, all such type that shows is left out, and likewise for the type that
        // does not. Each pass leaves out some type, so the passes end.
        loop {
            let all = texts.len();
            texts.retain(|id| !limited.get(id).is_some_and(|l| l.graphics.iter().zip(&self.past_limit).any(|(draws, past)| *draws && *past)));
            self.held |= texts.len() < all;
            self.keep_layouts(doc, threads, &clipping, &mut texts);
            let (first, rest): (Vec<NodeId>, Vec<NodeId>) = texts.iter().copied().partition(|id| limited.contains_key(id));
            if first.is_empty() {
                break;
            }
            let (before, left) = (doc.layers.clone(), self.work.graphics_budget());
            let stayed = self.outline(doc, &first);
            if stayed.is_empty() {
                texts = rest;
                break;
            }
            // The type of a painted clipping story stays type together, so its paint is not taken apart.
            // What the story took from the limit it is not past is then left for other type, so the type
            // after the first story past a limit is tried again.
            let story = |id: &NodeId| limited.get(id).and_then(|l| l.story);
            let mut stories: HashSet<NodeId> = HashSet::new();
            for s in &stayed {
                let Some(l) = limited.get(&s.id).filter(|l| l.story.is_some()) else { continue };
                stories.extend(l.story);
                // Of a story with graphics that show and others that do not, only one kind may be past
                // the limit.
                let shows = usize::from(s.copies_show.unwrap_or(l.graphics[1]));
                if s.left[shows] == 0 {
                    self.past_limit[shows] = true;
                    break;
                }
            }
            if stories.is_empty() {
                let left = self.work.graphics_budget();
                for l in stayed.iter().filter_map(|s| limited.get(&s.id)) {
                    let shows = usize::from(l.graphics[1]);
                    self.past_limit[shows] |= left[shows] == 0;
                }
                let stayed: HashSet<NodeId> = stayed.iter().map(|s| s.id).collect();
                texts.retain(|id| !stayed.contains(id));
            } else {
                texts.retain(|id| !story(id).is_some_and(|s| stories.contains(&s)));
            }
            // An image or link that the outlines added is not shown any more, and is not saved.
            doc.layers = before;
            doc.drop_lookup_cache();
            self.work.set_graphics_budget(left);
        }
        self.outline(doc, &texts);
    }

    /// The type among `texts`, type of the layers of `doc`, that stays type past the limit on inline
    /// graphics. Type in a clipping path, and a clipping path whose characters paint nothing, become a
    /// region without the graphics. In a clipping group that paints as its type does
    /// ([`painted_piece_holder`]), characters that paint become art with the graphics, and all the type
    /// of the group is limited when some of it is.
    fn limited(&self, doc: &Document, texts: &[NodeId]) -> HashMap<NodeId, Limited> {
        let mut limited = HashMap::new();
        let mut stories: HashMap<NodeId, [bool; 2]> = HashMap::new();
        for id in texts {
            let Some(text) = doc.node(*id).filter(|n| needs_graphics_art(n)) else { continue };
            let paints = || {
                let paint = text.clip_paint();
                paint.fill.is_some() || paint.stroke.is_some()
            };
            let story = painted_piece_holder(doc, *id);
            let draws_graphics = match clips_by(doc, *id) {
                Clips::Nothing => true,
                Clips::Holder(_) => paints(),
                Clips::Part { .. } => paints_beside_region(doc, *id),
            };
            if !draws_graphics {
                continue;
            }
            let shows = self.work.shows(doc, *id);
            if let Some(story) = story {
                stories.entry(story).or_default()[usize::from(shows)] = true;
            } else {
                limited.insert(*id, Limited { graphics: [!shows, shows], story: None });
            }
        }
        if !stories.is_empty() {
            limited.extend(texts.iter().filter_map(|id| {
                let story = painted_piece_holder(doc, *id)?;
                Some((*id, Limited { graphics: *stories.get(&story)?, story: Some(story) }))
            }));
        }
        limited
    }

    /// Take out of `texts`, the type of the layers of `doc` that becomes outlines, the type with an id
    /// of `repeated` unless each object with that id is in `texts`: outlining finds an object by its
    /// id, and would take one that stays type. An object that can stay type past the limit on inline
    /// graphics ([`needs_graphics_art`]) counts as one that does.
    fn keep_repeated(&mut self, doc: &Document, repeated: &HashSet<NodeId>, texts: &mut Vec<NodeId>) {
        // For each such id, how many objects have it that are not in `texts`.
        let mut staying: HashMap<NodeId, isize> = HashMap::new();
        for id in texts.iter().filter(|id| repeated.contains(id)) {
            *staying.entry(*id).or_default() -= 1;
        }
        if staying.is_empty() {
            return;
        }
        for layer in &doc.layers {
            layer.walk(&mut |n| {
                if let Some(count) = staying.get_mut(&n.id) {
                    *count += if needs_graphics_art(n) { 2 } else { 1 };
                }
            });
        }
        let all = texts.len();
        texts.retain(|id| staying.get(id).is_none_or(|count| *count == 0));
        self.held |= texts.len() < all;
    }

    /// Take out of `texts`, the type of the layers that becomes outlines, the type in a live object that
    /// clips when other type there stays type: that object, one of `regions`, becomes one region with all
    /// the type in it. Type that shares its id with type in two such objects ties them together.
    fn keep_regions(&mut self, regions: &Regions, texts: &mut Vec<NodeId>) {
        if texts.is_empty() || regions.inside.is_empty() {
            return;
        }
        let outlined: HashSet<NodeId> = texts.iter().copied().collect();
        let staying = regions.holders.iter().filter(|(id, _)| !outlined.contains(id));
        let mut left: Vec<usize> = staying.flat_map(|(_, lives)| lives).copied().collect();
        let mut seen = vec![false; regions.inside.len()];
        let mut kept: HashSet<NodeId> = HashSet::new();
        while let Some(live) = left.pop() {
            if seen.get_mut(live).is_none_or(|seen| std::mem::replace(seen, true)) {
                continue;
            }
            for id in regions.inside.get(live).into_iter().flatten() {
                if kept.insert(*id) {
                    left.extend(regions.holders.get(id).into_iter().flatten());
                }
            }
        }
        let before = texts.len();
        texts.retain(|id| !kept.contains(id));
        self.held |= texts.len() < before;
    }

    /// Take out of `texts`, the type of the layers of `doc` that becomes outlines, the type that other
    /// type which stays type lays its text out by.
    ///
    /// - The other frames of its story, one of `threads`. A live object that clips becomes one region
    ///   with all the type in it, and can be past a limit, so the stories with a frame in one stay
    ///   type, along with the rest of the type there.
    /// - The type that shapes a text wrap, when area type below the wrap stays type ([`Wraps`]): that
    ///   text goes around the box of type, and around the letters of its outlines.
    /// - The type in the live objects that clip, `clipping`, beside type that these take out
    ///   ([`Self::keep_regions`]).
    fn keep_layouts(&mut self, doc: &Document, threads: &[Vec<NodeId>], clipping: &Regions, texts: &mut Vec<NodeId>) {
        if texts.is_empty() {
            return;
        }
        let wraps = Wraps::of(&doc.layers);
        if threads.is_empty() && wraps.shaping.is_empty() {
            return;
        }
        // The live object that clips and holds each type, looked up once for all the passes below.
        let mut lives: HashMap<NodeId, NodeId> = HashMap::new();
        for id in texts.iter().chain(threads.iter().flatten()) {
            if let Clips::Part { live: Some(live), .. } = clips_by(doc, *id) {
                lives.insert(*id, live);
            }
        }
        let region = |id: NodeId| lives.get(&id).copied();
        let mut regions: HashSet<NodeId> = HashSet::new();
        loop {
            let before = texts.len();
            let outlined: HashSet<NodeId> = texts.iter().copied().collect();
            let stays = |id: &NodeId| doc.node(*id).is_some_and(is_type) && (!outlined.contains(id) || region(*id).is_some());
            let kept: HashSet<NodeId> = threads.iter().filter(|thread| thread.iter().any(stays)).flatten().copied().collect();
            regions.extend(kept.iter().filter_map(|id| region(*id)));
            texts.retain(|id| !kept.contains(id) && !region(*id).is_some_and(|live| regions.contains(&live)));
            let held = wraps.held(|id| !outlined.contains(id) || kept.contains(id));
            texts.retain(|id| !held.contains(id));
            if texts.len() == before {
                break;
            }
            self.held = true;
            self.keep_regions(clipping, texts);
        }
    }

    /// One note for each reason type stays type.
    pub(super) fn warnings(&self) -> impl Iterator<Item = String> {
        [
            (self.too_many, "type in a clipping path that makes too many objects was not converted to outlines"),
            (
                self.held,
                "type that would look different as outlines, such as type in a repeat, blend, symbol or opacity mask, was not converted to outlines",
            ),
        ]
        .into_iter()
        .filter(|(stays, _)| *stays)
        .map(|(_, note)| note.to_string())
    }

    /// Make outlines of `texts`, type of the layers of `doc`. Returns the type with inline graphics
    /// among them that stayed type, as past the limit on their art, in the order of `texts`.
    fn outline(&mut self, doc: &mut Document, texts: &[NodeId]) -> Vec<Stayed> {
        let mut stayed = vec![];
        let outlined: HashSet<_> = texts.iter().copied().collect();
        for text in texts {
            let stays = match outline_text_in_place(doc, *text, &mut self.work, &|id| outlined.contains(&id), &|_| {}) {
                // Type with inline graphics past the limit on their art, which draws another way with
                // instances of them: what clipping type paints, or the type itself.
                Ok(Some(out)) => out.painted.iter().any(holds_graphics),
                Ok(None) => {
                    let left = doc.node(*text);
                    self.held |= left.is_some_and(is_type) && painted_clipping_piece(doc, *text);
                    left.is_some_and(holds_graphics)
                }
                Err(_) => {
                    self.too_many = true;
                    false
                }
            };
            if stays {
                stayed.push(Stayed { id: *text, copies_show: self.work.separated_graphics_stay(), left: self.work.graphics_budget() });
            }
        }
        self.held |= !stayed.is_empty();
        stayed
    }

    /// The type of the objects of `art`, a layer of `doc`, that becomes outlines: all but the type
    /// that its use tells apart. In the art of a symbol with a part that an instance changes,
    /// clipping type stays type too: its outlines can add an object, which moves what the paths of
    /// the parts name. `doc` finds only one of the objects with an id of `repeated`, so what each of them
    /// clips is not known. Such type becomes outlines only when that makes no difference.
    fn convertible(&mut self, doc: &Document, art: &Node, used: Use, repeated: &HashSet<NodeId>) -> Vec<NodeId> {
        let mut texts = vec![];
        types(art, Around::default(), used, &self.random, &mut texts);
        let paths = used.parts.filter(|paths| !paths.is_empty());
        let paints = paths.into_iter().flatten().filter(|(_, paints)| **paints);
        // A gradient that an instance gives a group fits the box of the type in it.
        let mut painted: HashSet<NodeId> = HashSet::new();
        for part in paints.filter_map(|(path, _)| symbol_overrides::part(art, path)) {
            part.walk(&mut |n| painted.extend(is_type(n).then_some(n.id)));
        }
        let all = texts.len();
        texts.retain(|t| {
            let unknown = repeated.contains(&t.id);
            let moves_parts = paths.is_some() && (unknown || in_clipping_path(doc, t.id));
            // A live object in a clipping path becomes the region it clips to, its copies in place.
            let spaces_copies = t.copies.is_some_and(|live| unknown || !in_clipping_path(doc, live));
            let clips = if unknown { Clips::Nothing } else { clips_by(doc, t.id) };
            // Whether `around`, an object that `t` is in, is outside the live object that becomes a region.
            let outside = |around: Option<NodeId>| {
                let live = if let Clips::Part { live, .. } = clips { live } else { None };
                around.is_some_and(|around| !live.is_some_and(|live| holds(doc, live, around)))
            };
            // The region of clipping type holds what its shape effects made. Art that is moved, scaled,
            // bent or mirrored takes the letters of type before those effects, and the region after them.
            let clips_reshaped = (unknown || !matches!(clips, Clips::Nothing)) && t.shaped && (used.moved || used.scaled || outside(t.reshaped));
            let differs = clips_reshaped
                || match clips {
                    // Type in a clipping path, other than the path itself, becomes the region that it or
                    // the live object there clips to, which paints nothing. What fits the box of the type
                    // inside that object is in the region. Type that paints there also becomes outlines
                    // beside the region, which draw as those of other type do.
                    Clips::Part { .. } => outside(t.fitted) || (t.repaints && paints_beside_region(doc, t.id)),
                    _ => t.differs || t.fitted.is_some(),
                };
            !(differs || t.total || painted.contains(&t.id) || moves_parts || spaces_copies)
        });
        self.held |= texts.len() < all;
        texts.into_iter().map(|t| t.id).collect()
    }

    /// `art` with the type of its objects that can as outlines ([`Self::convertible`]), its opacity
    /// masks left as they are. Type that text in `art` goes around stays type when that text does
    /// ([`Self::keep_layouts`]). The stories of a document that is opened are those of its layers.
    fn objects(&mut self, doc: &mut Document, art: &Arc<Node>, used: Use) -> Arc<Node> {
        // The objects of a document are found by id in its layers.
        let layers = std::mem::replace(&mut doc.layers, vec![Arc::clone(art)]);
        self.work.set_layers_show(if used.hidden { LayersShow::Hidden } else { LayersShow::Drawn });
        // This art takes no part in a page that is a knockout group.
        let page_knockout = std::mem::take(&mut doc.page_knockout);
        self.layers(doc, &[], used);
        doc.page_knockout = page_knockout;
        self.work.set_layers_show(LayersShow::AsLayers);
        let outlined = std::mem::replace(&mut doc.layers, layers);
        outlined.into_iter().next().unwrap_or_else(|| Arc::clone(art))
    }

    /// Make outlines of the type in the opacity masks of `art` and of the objects in it, masks
    /// within the art of masks included. Objects without such type stay shared.
    fn masks(&mut self, doc: &mut Document, art: &mut Arc<Node>, used: Use) {
        // The paths of a symbol's parts name no object of a mask.
        if let Some(changed) = self.with_masks_outlined(doc, art, Use { parts: None, ..used }) {
            *art = Arc::new(changed);
        }
    }

    /// `n` with the type of its masks as outlines ([`Self::masks`]), if there is any. `used` tells whether
    /// `n` itself is hidden: the root of a mask's art or of a definition draws also when it is.
    fn with_masks_outlined(&mut self, doc: &mut Document, n: &Node, used: Use) -> Option<Node> {
        // The fill, the stroke and the effects of an object around `n` take its shapes without its masks.
        let unpainted = n.opacity <= 0.0 && !used.blended;
        let mask = n.extras().mask.as_ref().and_then(|mask| {
            // What `n` removes at 0% opacity is its shape without its own mask, and the art of a mask takes
            // no part in the groups around its object.
            let used = Use { hidden: used.hidden || unpainted || mask.disabled, knocks_out: false, ..used };
            let mut art = self.objects(doc, &mask.art, used);
            self.masks(doc, &mut art, used);
            (!Arc::ptr_eq(&art, &mask.art)).then_some(art)
        });
        // An envelope bends the masks of its contents, and copies and steps take theirs along.
        let live = places_by_box(n) || matches!(n.kind, NodeKind::Envelope { .. });
        let removes = used.knocks_out && !n.knockout_shape;
        let used = Use {
            hidden: used.hidden || (unpainted && !removes),
            moved: used.moved || live,
            scaled: used.scaled || live,
            knocks_out: n.knocks_out(used.knocks_out),
            blended: used.blended || matches!(n.kind, NodeKind::Blend { .. }),
            ..used
        };
        let mut children: Vec<(usize, Node)> = vec![];
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let used = Use { hidden: used.hidden || !c.visible, ..used };
            children.extend(self.with_masks_outlined(doc, c, used).map(|child| (i, child)));
        }
        if mask.is_none() && children.is_empty() {
            return None;
        }
        let mut out = n.clone();
        if let Some(art) = mask
            && let Some(mask) = out.extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
        if let Some(members) = out.children_mut() {
            for (i, child) in children {
                if let Some(member) = members.get_mut(i) {
                    *member = Arc::new(child);
                }
            }
        }
        Some(out)
    }

    /// `art`, the art of a definition, with its type as outlines. Its objects keep their type when
    /// `same` finds that their outlines change what uses of the definition are measured by.
    fn definition(&mut self, doc: &mut Document, art: &Arc<Node>, used: Use, same: impl Fn(&Node, &Node) -> bool) -> Arc<Node> {
        let mut out = self.objects(doc, art, used);
        if !Arc::ptr_eq(&out, art) && !same(art, &out) {
            self.held = true;
            out = Arc::clone(art);
        }
        self.masks(doc, &mut out, used);
        out
    }

    fn definitions(&mut self, doc: &mut Document) {
        let brushes = stored_brushes(doc);
        let brush_type = brushes.iter().any(|(_, b)| b.art().into_iter().any(holds_type));
        // The layers' art is already done, so what is left is in the definitions.
        if !brush_type && !doc.art_roots().skip(doc.layers.len()).any(|art| holds_type(art)) {
            return;
        }
        let uses = Uses::of(doc, &brushes);
        let arts: Vec<(String, Arc<Node>)> = doc.symbols.iter().map(|s| (s.name.clone(), Arc::clone(&s.art))).collect();
        for (i, (name, art)) in arts.iter().enumerate() {
            let measured = uses.measured.contains(name);
            let used = Use { parts: uses.parts.get(name), moved: true, scaled: uses.scaled.contains(name), ..Use::default() };
            let out = self.definition(doc, art, used, |a, b| !measured || same_box(a.geometric_bounds(), b.geometric_bounds()));
            if let Some(symbol) = doc.symbols.get_mut(i) {
                symbol.art = out;
            }
        }
        let designs: Vec<Arc<Node>> = doc.graph_designs.iter().map(|d| Arc::clone(&d.art)).collect();
        for (i, art) in designs.iter().enumerate() {
            let mut out = self.definition(doc, art, Use { moved: true, scaled: true, totals: true, ..Use::default() }, same_design);
            if !Arc::ptr_eq(&out, art) && out.count_with_masks() > GraphDesign::MAX_NODES {
                self.held = true;
                out = Arc::clone(art);
            }
            if let Some(design) = doc.graph_designs.get_mut(i) {
                design.art = out;
            }
        }
        // The document keeps its patterns meanwhile: type can be painted with another one.
        for (i, mut pattern) in doc.patterns.clone().into_iter().enumerate() {
            self.pattern(doc, &mut pattern);
            if let Some(stored) = doc.patterns.get_mut(i) {
                *stored = pattern;
            }
        }
        if let Some(mut edit) = doc.pattern_edit.take() {
            if let Some(original) = &mut edit.original {
                self.pattern(doc, original);
            }
            doc.pattern_edit = Some(edit);
        }
        if brush_type {
            for (slot, brush) in &brushes {
                self.brush(doc, *slot, brush);
            }
        }
    }

    /// A pattern repeats by its stored tile, whatever the box of its art. Its objects are looked at
    /// together: text in one goes around the others.
    fn pattern(&mut self, doc: &mut Document, pattern: &mut PatternDef) {
        if !pattern.art.iter().any(|art| holds_type(art)) {
            return;
        }
        let tile = Arc::new(Node::group(doc.alloc_id(), pattern.art.clone()));
        let out = self.definition(doc, &tile, Use::default(), |_, _| true);
        if let Some(art) = out.children() {
            pattern.art.clone_from(art);
        }
    }

    /// `brush`, the entry `slot` of the stored library, written back when its type became outlines. The
    /// entry keeps the fields that the brush doesn't have ([`update_entry`]).
    /// Art and Pattern brushes bend paths and leave type out, so theirs stays type, as does the
    /// type of art with random effects, which are seeded by the ids of the objects.
    fn brush(&mut self, doc: &mut Document, slot: usize, brush: &Brush) {
        if !brush.art().into_iter().any(holds_type) {
            return;
        }
        let scatter = match &brush.kind {
            BrushKind::Scatter(scatter) if !has_seeded_frame(&scatter.art) => scatter,
            _ => {
                self.held = true;
                return;
            }
        };
        // The objects of brushes can have the ids of others.
        let own = Arc::new(doc.reid(&scatter.art));
        let same = |a: &Node, b: &Node| same_box(a.visual_bounds(), b.visual_bounds()) && same_box(a.geometric_bounds(), b.geometric_bounds());
        // The strokes of the art scale with its copies.
        let out = self.definition(doc, &own, Use { moved: true, ..Use::default() }, same);
        if Arc::ptr_eq(&out, &own) {
            return;
        }
        let with_art =
            |art| Brush { name: brush.name.clone(), kind: BrushKind::Scatter(Scatter { art: Arc::unwrap_or_clone(art), ..scatter.clone() }) };
        let [own, out] = [own, out].map(with_art);
        if let Some(entry) = doc.unknown.get_mut(DOC_KEY).and_then(Value::as_array_mut).and_then(|list| list.get_mut(slot)) {
            // First the copy alone: the objects with outlines are found in the entry by its ids.
            update_entry_with_copy(entry, brush, &own);
            update_entry(entry, &own, &out);
        }
    }
}

fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// The live objects of some layers that clip, each of which becomes one region.
struct Regions {
    /// The type in each of them that holds any.
    inside: Vec<Vec<NodeId>>,
    /// The places in `inside` of the objects that hold each type.
    holders: HashMap<NodeId, Vec<usize>>,
}

impl Regions {
    fn of(layers: &[Arc<Node>]) -> Self {
        let mut inside: Vec<Vec<NodeId>> = vec![];
        clipping_lives(layers, false, false, &mut inside);
        inside.retain(|types| !types.is_empty());
        let mut holders: HashMap<NodeId, Vec<usize>> = HashMap::new();
        for (live, types) in inside.iter().enumerate() {
            for id in types {
                holders.entry(*id).or_default().push(live);
            }
        }
        Self { inside, holders }
    }
}

/// Add the type in each outermost live object of a clipping path in `nodes` to `out`: the type that
/// [`clips_by`] gives that object as its `live`, found without a lookup by id. `clips` tells that `nodes`
/// are the members of a clip group or clipping layer, and `part` that they are in a clipping path.
fn clipping_lives(nodes: &[Arc<Node>], clips: bool, part: bool, out: &mut Vec<Vec<NodeId>>) {
    let clip_at = if clips { vectorcraft_doc::clipping_path_in(nodes) } else { None };
    for (i, n) in nodes.iter().enumerate() {
        // A clip group clips by its clipping path alone, also in another clipping path.
        let part = clip_at.map_or(part, |at| at == i);
        if part && is_live(n) {
            let mut types = vec![];
            n.walk(&mut |c| types.extend(is_type(c).then_some(c.id)));
            out.push(types);
        } else if let Some(children) = n.children() {
            clipping_lives(children, n.clips(), part, out);
        }
    }
}

/// The ids that more than one object of `layers` has, as in a damaged file.
fn repeated_ids(layers: &[Arc<Node>]) -> HashSet<NodeId> {
    let (mut seen, mut repeated) = (HashSet::new(), HashSet::new());
    for layer in layers {
        layer.walk(&mut |n| {
            if !seen.insert(n.id) {
                repeated.insert(n.id);
            }
        });
    }
    repeated
}

/// The text wraps of some art. Hidden objects count: showing them lays the text out by them.
#[derive(Default)]
struct Wraps {
    /// The area type that can go around objects with a text wrap, that of layers and groups, bottom
    /// first.
    flows: Vec<NodeId>,
    /// The type that shapes a text wrap, each with the part of `flows` below the wrap in its layer or
    /// in the innermost group around it that has a text wrap.
    /// Objects of a file can share an id, so an id can be here more than once.
    shaping: Vec<(NodeId, Range<usize>)>,
}

impl Wraps {
    /// The text wraps of `roots`: layers, or the art of a definition or an opacity mask.
    fn of(roots: &[Arc<Node>]) -> Self {
        let mut wraps = Self::default();
        for root in roots {
            let first = wraps.flows.len();
            match &root.kind {
                // Text in a definition or a mask that is a plain group goes around the objects of the
                // group, and a wrap of the group itself is around none of its text.
                NodeKind::Group { children, clip: false } => children.iter().for_each(|c| wraps.add(c, first)),
                _ => wraps.add(root, first),
            }
        }
        wraps
    }

    /// Add those of `n`, in a layer or a group with a text wrap whose area type starts at `first`.
    fn add(&mut self, n: &Node, first: usize) {
        if n.extras().wrap.is_some() && !n.is_layer() {
            self.shape(n, first);
            // Area type in a group with a text wrap goes around the objects of the group, and the type
            // below the group goes around the group alone.
            if let NodeKind::Group { children, .. } = &n.kind {
                let inside = self.flows.len();
                children.iter().for_each(|c| self.add(c, inside));
            }
            return;
        }
        match &n.kind {
            NodeKind::Text(t) if matches!(t.kind, TextKind::Area { .. }) => self.flows.push(n.id),
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => children.iter().for_each(|c| self.add(c, first)),
            _ => {}
        }
    }

    /// Add the type that shapes the wrap around `n`: a clip group, also one in a clipping path, is
    /// wrapped by its clipping path, and a plain group by its members.
    fn shape(&mut self, n: &Node, first: usize) {
        match &n.kind {
            NodeKind::Group { children, clip: false } => children.iter().for_each(|c| self.shape(c, first)),
            NodeKind::Group { clip: true, .. } => n.clipping_path().into_iter().for_each(|c| self.shape(c, first)),
            _ => {
                let below = first..self.flows.len();
                n.walk(&mut |c| {
                    if is_type(c) {
                        self.shaping.push((c.id, below.clone()));
                    }
                });
            }
        }
    }

    /// The type that shapes the wraps above area type for which `stays` holds.
    fn held(&self, stays: impl Fn(&NodeId) -> bool) -> HashSet<NodeId> {
        // How many of the area type objects before each place stay type.
        let mut staying = vec![0usize];
        let mut found = 0;
        for id in &self.flows {
            found += usize::from(stays(id));
            staying.push(found);
        }
        let any = |below: &Range<usize>| staying.get(below.start) != staying.get(below.end);
        self.shaping.iter().filter(|(_, below)| any(below)).map(|(id, _)| *id).collect()
    }
}

/// Does `n` hold type, opacity masks included?
fn holds_type(n: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |c| found |= is_type(c));
    found
}

/// Is object `id` of `doc` object `holder`, or in it?
fn holds(doc: &Document, holder: NodeId, id: NodeId) -> bool {
    doc.ancestry(id).is_some_and(|around| around.contains(&holder))
}

/// Whether type `id` of `doc` is in a clipping path that paints as its type does, and paints there, shown
/// or hidden. What it paints then becomes outlines of its own beside the region. Type in a clip group or
/// layer within the clipping path gives only its shape, unless that object has fills or strokes of its
/// own for which the clipping path paints it whole, with the type in it that paints ([`paints_in`]).
fn paints_beside_region(doc: &Document, id: NodeId) -> bool {
    let Clips::Part { holder, live: None } = clips_by(doc, id) else { return false };
    if !painted_clipping_piece(doc, id) || !doc.node(id).is_some_and(Node::paints_as_clip) {
        return false;
    }
    let around = doc.ancestry(id).unwrap_or_default();
    let within = around.iter().skip_while(|a| **a != holder).skip(1).filter(|a| **a != id);
    let plain = |n: &Node| matches!(n.kind, NodeKind::Group { clip: false, .. });
    let Some(whole) = within.filter_map(|a| doc.node(*a)).find(|n| !plain(n)) else { return true };
    if whole.appearance.items.is_empty() {
        return false;
    }
    let Some(paint) = doc.node(holder).and_then(Node::clipping_path).map(|clip| clip.clip_paint()) else { return false };
    let mut searched = HashSet::new();
    paint.fill.iter().chain(&paint.stroke).any(|piece| paints_in(piece, id, &mut searched))
}

/// Whether `n`, art that is drawn, draws object `id` as `n` or in it. Of the clipping path of a clip
/// group or layer it draws only what that paints ([`Node::clip_paint`]): the rest gives only a region.
/// The fills and the strokes of a clipping path hold the same clip groups and layers, so each is searched
/// once: `searched` names those without `id`.
pub(super) fn paints_in(n: &Node, id: NodeId, searched: &mut HashSet<NodeId>) -> bool {
    if n.id == id {
        return true;
    }
    let clip = n.clipping_path_index();
    if clip.is_some() && !searched.insert(n.id) {
        return false;
    }
    n.children().into_iter().flatten().enumerate().any(|(i, c)| {
        if Some(i) == clip {
            let paint = c.clip_paint();
            paint.fill.iter().chain(&paint.stroke).any(|piece| paints_in(piece, id, searched))
        } else {
            paints_in(c, id, searched)
        }
    })
}

/// Add the type of `n` and the objects in it to `out`, opacity masks left out. `around` tells what
/// `n` is in, and `random` names the symbols with random effects ([`random_symbols`]).
fn types(n: &Node, around: Around, used: Use, random: &HashSet<String>, out: &mut Vec<Type>) {
    let solid = around.solid || effects::has_solid(n) || effects::has_revolve(n);
    if let NodeKind::Text(t) = &n.kind {
        let tiled = |paint: &Paint| matches!(paint, Paint::Pattern { .. });
        // Whether its outlines can hold the art of inline graphics. The geometry effects of flat type
        // measure its letters alone, and those of its outlines all the art they hold. The fill and the
        // stroke of an object around it likewise take only its letters. A Pathfinder operation that joins
        // shapes gives type with graphics the style of its letters, and outlines that of the art in front. A
        // mirrored copy of type works out the effects in the art of the graphics where it stands, and
        // one of outlines mirrors what they made.
        let graphics = used.on_page
            && !(used.moved || used.scaled || around.bent || around.mirrored || around.painted || around.combined)
            && (n.projection().is_some() || !effects::has_geometry(&n.appearance.effects));
        let repaints = t.runs.iter().any(|run| {
            let style = &run.style;
            run.inline.as_ref().is_some_and(|art| !graphics || random.contains(&art.symbol))
                || ((used.scaled || around.bent) && style.has_stroke())
                || ((used.moved || around.bent || around.mirrored) && (tiled(&style.fill) || tiled(&style.stroke)))
        });
        // Random effects are seeded by the id of the object, and the outlines have another one.
        // Crop marks stand around the box of the type.
        let frame = around.painted && t.type_path_appearance().is_some();
        // The outlines of type on a perspective plane hold what its shape effects made, on the plane.
        let (on_plane, reshapes) = (n.projection().is_some(), effects::has_geometry(&n.appearance.effects));
        let baked = on_plane && (around.bent || (reshapes && (used.moved || around.mirrored)));
        out.push(Type {
            id: n.id,
            copies: around.copies,
            fitted: around.fitted,
            reshaped: around.reshaped,
            shaped: on_plane || reshapes,
            repaints,
            differs: repaints || frame || baked || solid || has_seeded_frame(n) || effects::has_crop_marks(n),
            total: used.totals && holds_total(n),
        });
    }
    // The effects of a fill or stroke work on type as one shape, and on each piece of its outlines
    // (such as those of a run of another color) by itself.
    let painted_with_effects = |item: &AppearanceItem| effects::draws(item) && item.effects().iter().any(|e| e.visible);
    let fits = n.appearance.has_unplaced_gradient()
        || effects::has_geometry(&n.appearance.effects)
        || effects::has_crop_marks(n)
        || n.appearance.items.iter().any(painted_with_effects);
    // A Mirror Repeat has a fixed axis.
    let mirrors = matches!(&n.kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Mirror { .. }));
    let bends = matches!(n.kind, NodeKind::Envelope { .. });
    let inside = Around {
        copies: around.copies.or((places_by_box(n) && !mirrors).then_some(n.id)),
        mirrored: around.mirrored || mirrors,
        bent: around.bent || bends,
        reshaped: around.reshaped.or((bends || mirrors).then_some(n.id)),
        fitted: around.fitted.or(fits.then_some(n.id)),
        painted: around.painted || n.appearance.paints_members(),
        combined: around.combined || effects::has_pathfinder(n),
        solid,
    };
    for child in n.children().into_iter().flatten() {
        types(child, inside, used, random, out);
    }
}

/// The symbols of `doc` whose art has random effects ([`has_seeded_frame`]), its own or that of a symbol
/// that an instance or an inline graphic in it shows, however deep.
fn random_symbols(doc: &Document) -> HashSet<String> {
    let mut names: HashSet<String> = doc.symbols.iter().filter(|s| has_seeded_frame(&s.art)).map(|s| s.name.clone()).collect();
    if names.is_empty() {
        return names;
    }
    let mut shown_in: HashMap<&str, Vec<&str>> = HashMap::new();
    for symbol in &doc.symbols {
        walk_with_masks(&symbol.art, &mut |n| match &n.kind {
            NodeKind::SymbolInstance { symbol: shown, .. } => shown_in.entry(shown).or_default().push(&symbol.name),
            NodeKind::Text(t) => {
                for art in t.runs.iter().filter_map(|run| run.inline.as_ref()) {
                    shown_in.entry(&art.symbol).or_default().push(&symbol.name);
                }
            }
            _ => {}
        });
    }
    let mut left: Vec<String> = names.iter().cloned().collect();
    while let Some(name) = left.pop() {
        for holder in shown_in.remove(name.as_str()).into_iter().flatten() {
            if names.insert(holder.to_string()) {
                left.push(holder.to_string());
            }
        }
    }
    names
}

/// Does `n` place copies or steps by the boxes of the objects in it?
fn places_by_box(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. })
}

/// The brushes of `doc`'s stored library that read as one, each with its place in the library.
fn stored_brushes(doc: &Document) -> Vec<(usize, Brush)> {
    let stored = doc.unknown.get(DOC_KEY).and_then(Value::as_array);
    stored.into_iter().flatten().enumerate().filter_map(|(slot, raw)| Some((slot, Brush::from_json(raw.clone()).ok()?))).collect()
}

/// What the uses of the symbols of a document ask of their art, by the symbols' names.
#[derive(Default)]
struct Uses {
    /// The parts of each symbol that instances change.
    parts: HashMap<String, Paths>,
    /// The symbols whose box takes part in placing art: those with 9-slice guides, which stand at
    /// fractions of the box, those in a Repeat, a Blend, a graph design or a brush, those shown as
    /// inline graphics, and those in their art.
    measured: HashSet<String>,
    /// The symbols drawn at another size than their art's, and those in their art.
    scaled: HashSet<String>,
}

impl Uses {
    fn of(doc: &Document, brushes: &[(usize, Brush)]) -> Self {
        let mut uses = Self::default();
        uses.measured.extend(doc.symbols.iter().filter(|s| doc.symbol_nine_slice(&s.name).is_some()).map(|s| s.name.clone()));
        for art in doc.art_roots() {
            uses.note(art, false, false);
        }
        for art in doc.graph_designs.iter().map(|d| &*d.art).chain(brushes.iter().flat_map(|(_, b)| b.art())) {
            uses.note(art, true, true);
        }
        uses.measured = with_nested(doc, uses.measured);
        uses.scaled = with_nested(doc, uses.scaled);
        uses
    }

    /// Note the instances in `n`, opacity masks included. `measured` and `scaled` tell that art
    /// around `n` places it by its box or draws it at other sizes.
    fn note(&mut self, n: &Node, measured: bool, scaled: bool) {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let extras = n.extras();
                for o in &extras.symbol_overrides {
                    *self.parts.entry(symbol.clone()).or_default().entry(o.path.clone()).or_default() |= o.fill.is_some() || o.stroke.is_some();
                }
                if measured {
                    self.measured.insert(symbol.clone());
                }
                if scaled || !keeps_size(*xf) || n.art_stroke_scale() != 1.0 || extras.perspective.is_some() {
                    self.scaled.insert(symbol.clone());
                }
            }
            NodeKind::Text(t) => {
                for art in t.runs.iter().filter_map(|run| run.inline.as_ref()) {
                    self.measured.insert(art.symbol.clone());
                    self.scaled.insert(art.symbol.clone());
                }
            }
            _ => {}
        }
        let placed = places_by_box(n);
        let (measured, scaled) = (measured || placed, scaled || placed || matches!(n.kind, NodeKind::Envelope { .. }));
        for child in n.children().into_iter().flatten() {
            self.note(child, measured, scaled);
        }
        if let Some(mask) = &n.extras().mask {
            self.note(&mask.art, measured, scaled);
        }
    }
}

/// `names` with the symbols that instances in their art show, however deep.
fn with_nested(doc: &Document, mut names: HashSet<String>) -> HashSet<String> {
    let mut arts: HashMap<&str, &Node> = HashMap::new();
    for symbol in &doc.symbols {
        arts.entry(&symbol.name).or_insert(&symbol.art);
    }
    let mut left: Vec<&Node> = names.iter().filter_map(|name| arts.get(name.as_str()).copied()).collect();
    while let Some(art) = left.pop() {
        walk_with_masks(art, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && names.insert(symbol.clone())
            {
                left.extend(arts.get(symbol.as_str()).copied());
            }
        });
    }
    names
}

/// Does `xf` only move, turn and mirror?
fn keeps_size(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    [a.hypot(b) - 1.0, c.hypot(d) - 1.0, a * c + b * d].iter().all(|v| v.abs() < 1e-6)
}

/// Are `a` and `b` the same box, up to rounding?
fn same_box(a: Option<Rect>, b: Option<Rect>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Does a graph fit design art `b` as it fits `a`: by the box of its backmost object, or by its own,
/// and with no more objects than a design may have?
fn same_design(a: &Node, b: &Node) -> bool {
    let backmost = |n: &Node| n.children().and_then(|c| c.first()).and_then(|c| c.geometric_bounds());
    same_box(a.geometric_bounds(), b.geometric_bounds()) && same_box(backmost(a), backmost(b)) && b.count_with_masks() <= GraphDesign::MAX_NODES
}
