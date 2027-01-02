//! Symbols whose art holds an image that staging makes ([`holds_stage`]), such as a Rasterize image that
//! Transform effects move.
//!
//! Staging puts such images in the art of a symbol once, for all its instances. Three kinds of objects need
//! more than that image:
//!
//! - An object that builds its art from the outlines of its members ([`super::builds_from_outlines`]), and an
//!   instance or live object whose own effects reshape its art ([`StagedSymbols::reshapes_own_art`]), show
//!   their instances with the live art of their symbols, under names that only the export uses.
//! - Groups with effects, fills or strokes of their own stay live in a symbol, so that each instance applies
//!   them. They would reshape the images and not the art the images are made of. An instance of such a symbol
//!   is staged as the group of its placed art, and so is one of a symbol whose adjusted and live objects, and
//!   groups that become one image ([`staged_whole`]), stay as they are because other instances change parts of
//!   it. An inline graphic of type that shows such a symbol gets a symbol of its own with that art
//!   ([`super::inline`]).
//! - Type that becomes one image with its painted frame has the colors and the stroke widths of the symbol in that
//!   image. An instance that changes the look of such a symbol is staged as the group of its placed art too, and so is
//!   one of a symbol in which a live object shows that instance. The other instances show the image in the symbol.
//!   In all placed art, such type stays type until staging makes its image ([`mark_framed_type`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::live::shows_hidden_members;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, Node, NodeKind, Symbol, symbol_overrides};
use vectorcraft_render::effects;

use super::inline::StagedGraphics;
use super::moved::changes_symbol_art;
use super::report::{FlattenReport, Target};
use super::{
    builds_from_outlines, changed_symbols, draws_member_images, holds_shown_stage, holds_stage, is_container, moves_live_images, staged_masks,
    staged_whole, symbols_changed_in,
};

/// Starts the export's name for a symbol with live art, before a number that no symbol has after it.
const LIVE: &str = "\0live art ";

/// What [`super::staged_document`] knows of the symbols of its document.
#[derive(Default)]
pub(super) struct StagedSymbols {
    /// The symbols whose art holds an image that moves, also through the instances in it.
    moving: BTreeSet<String>,
    /// Those of `moving` with groups that staging leaves live in the symbol, also through its instances. A symbol with a
    /// live object that shows an instance which changes one of `framed` counts too.
    groups: BTreeSet<String>,
    /// Those of `moving` with adjusted and live objects and groups that staging leaves as they are
    /// ([`FlattenReport::keeps_parts`]), also through its instances. A symbol with changed parts whose art holds an
    /// instance that changes one of `framed` counts too.
    parts: BTreeSet<String>,
    /// Those of `moving` with type that becomes one image with its painted frame, also through its instances, and with
    /// an instance that changes the look of the art ([`changes_look`]).
    framed: BTreeSet<String>,
    /// Starts the names of the symbols with live art. Empty before the document is looked at.
    prefix: String,
    /// The symbols whose live art objects show, still to be added to the document.
    wanted: BTreeSet<String>,
    /// The symbols made for the inline graphics of type.
    pub graphics: StagedGraphics,
}

impl StagedSymbols {
    /// Those of the document of `to`, in which instances change parts of the symbols `overridden`.
    pub fn of(to: Target, overridden: &BTreeSet<String>) -> Self {
        let d = to.doc;
        let mut shown_by: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let repainted = repainted_symbols(d);
        for s in &d.symbols {
            let mut shown = vec![];
            drawn_symbols(&s.art, (false, true, ClipGraphics::of_symbol(repainted.contains(s.name.as_str()))), true, &mut shown);
            for symbol in shown {
                shown_by.entry(symbol).or_default().insert(&s.name);
            }
        }
        let named = |holds: &dyn Fn(&Symbol) -> bool| -> BTreeSet<String> { d.symbols.iter().filter(|s| holds(s)).map(|s| s.name.clone()).collect() };
        let mut found = Self { moving: with_symbols_around(&shown_by, named(&|s| holds_stage(&s.art, to))), ..Default::default() };
        if found.moving.is_empty() {
            return found;
        }
        let used: HashSet<usize> = d.symbols.iter().filter_map(|s| s.name.strip_prefix(LIVE)?.split(':').next()?.parse::<usize>().ok()).collect();
        let free = (0..=used.len()).find(|i| !used.contains(i)).unwrap_or_default();
        found.prefix = format!("{LIVE}{free}:");
        let moving = |s: &Symbol| found.moving.contains(&s.name);
        let changed = changed_symbols(d, &changes_look);
        let mut framed = with_symbols_around(&shown_by, named(&|s| moving(s) && frames_type(&s.art, to, true)));
        framed.retain(|name| changed.contains(name));
        found.framed = framed;
        let groups = named(&|s| moving(s) && drawn(&s.art, true) && found.keeps_groups(&s.art, to, (false, repainted.contains(s.name.as_str()))));
        // Staging leaves the instances in the art of an overridden symbol as they are, so one that changes framed type would
        // show the image in its own symbol there.
        let parts =
            named(&|s| moving(s) && overridden.contains(&s.name) && (found.keeps_parts(&s.art, to, true) || found.shows_changed_frames(&s.art)));
        found.groups = with_symbols_around(&shown_by, groups);
        found.parts = with_symbols_around(&shown_by, parts);
        found
    }

    /// Does the art of `symbol` hold an image that moves, also through the instances in it?
    pub fn moves(&self, symbol: &str) -> bool {
        self.moving.contains(symbol)
    }

    /// Does the art of `n` hold an image that moves, its own members' or that of the symbols it shows?
    pub fn holds(&self, n: &Node, to: Target) -> bool {
        holds_stage(n, to) || self.shows_moving(n)
    }

    /// Does type in `n` show a symbol inline whose art holds an image that moves? Type in a clipping path of
    /// `n` that only clips draws no graphics and does not count, unless it is in live art ([`drawn_symbols`]).
    pub fn shows_moving_inline(&self, n: &Node) -> bool {
        self.draws_moving_inline(n, false)
    }

    /// [`Self::shows_moving_inline`] of `n`, which with `in_live` is in live art.
    fn draws_moving_inline(&self, n: &Node, in_live: bool) -> bool {
        let in_live = in_live || vectorcraft_doc::live::is_live(n);
        let clip = if in_live { None } else { n.unpainted_clip_index() };
        effects::inline_symbols(n).any(|symbol| self.moves(symbol))
            || n.children().is_some_and(|ch| ch.iter().enumerate().any(|(at, c)| clip != Some(at) && self.draws_moving_inline(c, in_live)))
    }

    /// Is `n`, or an object inside it, an instance of a symbol whose art holds an image that moves, or type
    /// that shows one inline?
    fn shows_moving(&self, n: &Node) -> bool {
        !self.moving.is_empty()
            && (matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.moves(symbol))
                || effects::inline_symbols(n).any(|symbol| self.moves(symbol))
                || n.children().is_some_and(|ch| ch.iter().any(|c| self.shows_moving(c))))
    }

    /// Does group or layer `n` have effects of its own that reshape the images in the symbols that its visible
    /// members show? One whose own fills and strokes alone draw more than its members does not count: they paint
    /// nothing for a symbol instance.
    pub fn reshapes_nested(&self, n: &Node) -> bool {
        self.reshapes_drawn_symbols(n, ClipGraphics::Painted)
    }

    /// [`Self::reshapes_nested`] with the inline graphics that `graphics` tells.
    fn reshapes_drawn_symbols(&self, n: &Node, graphics: ClipGraphics) -> bool {
        let clip = graphics.left_out(n);
        reshapes_art(n) && n.children().is_some_and(|ch| ch.iter().enumerate().any(|(at, c)| self.shows_drawn_moving(c, graphics.member(at, clip))))
    }

    /// Group `n` as [`effects::drawn_container_before_raster`] makes it, with the instances of symbols whose art
    /// holds an image that moves left as instances: each is marked as one in the art of its own symbol
    /// ([`vectorcraft_doc::NodeExtras::inside_symbols`]) while `n` is evaluated. Pathfinder effects and
    /// compound shapes collect the full art of their operands, so marking skips their subtrees. The
    /// evaluated art, including any copies of the instances, gets its original marks back.
    pub fn drawn_with_instances(&self, d: &Document, n: &Node) -> Option<Node> {
        let mut marked = n.clone();
        let mut original = HashMap::new();
        edit_with_masks(&mut marked, &|c| !effects::has_pathfinder(c), &mut |c| {
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind
                && self.moves(symbol)
                && !c.extras().inside_symbols.as_deref().is_some_and(|names| names.contains(symbol))
            {
                let mut names = c.extras().inside_symbols.as_deref().unwrap_or_default().to_vec();
                names.push(symbol.clone());
                let names: Arc<[String]> = names.into();
                let inside = &mut c.extras_mut().inside_symbols;
                // The allocation identifies this mark even when effects copy the node or change its ID.
                original.insert(names.as_ptr(), inside.replace(names));
            }
        });
        let mut drawn = effects::drawn_container_before_raster(d, &marked)?;
        edit_with_masks(&mut drawn, &|_| true, &mut |c| {
            if let Some(names) = &c.extras().inside_symbols
                && let Some(inside) = original.get(&names.as_ptr())
            {
                c.extras_mut().inside_symbols.clone_from(inside);
            }
        });
        Some(drawn)
    }

    /// Does symbol instance, type or live object `n` have geometry effects of its own that reshape images in
    /// the symbols it shows, inline in type? The bake makes one object of its art and applies those effects to
    /// it, so the art has to be live ([`Self::show_live_art`]). An object that is one image itself, and one with
    /// Transform effects alone, which move the finished images, do not count.
    pub fn reshapes_own_art(&self, n: &Node) -> bool {
        (matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Text(_)) || vectorcraft_doc::live::is_live(n))
            && has_reshaping_effects(n)
            && self.shows_moving(n)
            && effects::rasterize_stage(n).is_none()
            && effects::placed_image_group(n).is_none()
    }

    /// Does `n` draw an instance of a symbol whose art holds an image that moves, or show one inline in type?
    /// `graphics` tells which inline graphics count.
    /// The effects of a group do not reshape the symbols in the opacity masks of its members.
    fn shows_drawn_moving(&self, n: &Node, graphics: ClipGraphics) -> bool {
        if self.moving.is_empty() {
            return false;
        }
        let mut shown = vec![];
        drawn_symbols(n, (false, false, graphics), false, &mut shown);
        shown.iter().any(|symbol| self.moves(symbol))
    }

    /// Are the instances of `symbol` staged as groups of its art? With `groups_live`
    /// ([`FlattenReport::groups_live`]) its groups stay live there too, and do not count.
    pub fn placed_apart(&self, symbol: &str, groups_live: bool) -> bool {
        self.parts.contains(symbol) || (!groups_live && self.groups.contains(symbol))
    }

    /// Does instance `n` change the look of the art of `symbol`, which shows type with a painted frame that is one image
    /// there? Such an instance is staged as the group of its art.
    pub fn changes_framed_type(&self, n: &Node, symbol: &str) -> bool {
        self.framed.contains(symbol) && changes_look(n)
    }

    /// Is an instance in `n`, or `n` itself, one that changes framed type ([`Self::changes_framed_type`]) or takes the
    /// color of a Repeat?
    fn shows_changed_frames(&self, n: &Node) -> bool {
        !self.framed.is_empty() && !symbols_changed_in(n, &changes_look).is_disjoint(&self.framed)
    }

    /// Does `n`, art of a symbol, show a group or layer that staging leaves live there, with an image that
    /// moves in it: one whose own effects, fills or strokes change more than the place of the image, or an
    /// object with crop marks around it? Or an object that builds from the outlines of live art or reshapes it
    /// ([`Self::reshapes_own_art`]), which only the layers keep until its effects are evaluated? Or a live object that
    /// draws the images of its members ([`draws_member_images`]), one of which changes framed type
    /// ([`Self::shows_changed_frames`]): in a symbol, staging leaves that object as it is. `in_blend`: a
    /// blend around `n` can show its hidden members. `repainted`: an instance gives parts of the art a
    /// paint ([`repainted_symbols`]). The opacity masks in `n` count too.
    fn keeps_groups(&self, n: &Node, to: Target, (in_blend, repainted): (bool, bool)) -> bool {
        (reshapes_members(n) && n.children().into_iter().flatten().any(|c| holds_shown_stage(c, to)))
            || (draws_member_images(n, to) && self.shows_changed_frames(n))
            || self.reshapes_shown(n, to, ClipGraphics::of_symbol(in_blend || repainted))
            || mask_art(n).is_some_and(|art| self.keeps_groups(art, to, (false, false)))
            || any_drawn_member(n, in_blend, &|c, in_blend| self.keeps_groups(c, to, (in_blend, repainted)))
    }

    /// Do the own effects of `n` draw more than the finished images that move in the symbols it shows:
    /// effects that reshape the images ([`Self::reshapes_drawn_symbols`], [`Self::reshapes_own_art`]) or build
    /// from the outlines of live art, or crop marks around them?
    fn reshapes_shown(&self, n: &Node, to: Target, graphics: ClipGraphics) -> bool {
        self.reshapes_drawn_symbols(n, graphics)
            || self.reshapes_own_art(n)
            || (effects::has_outer_crop_marks(n) && super::holds_moved_members(n, self, to))
            || builds_from_outlines(n, self, to)
    }

    /// Does live object `n` show, at any depth and in the opacity masks of its members, an object whose own
    /// effects draw more than the finished images in the symbols that object shows ([`Self::reshapes_shown`]),
    /// or an instance or inline graphic of a symbol that leaves such an object to its instances
    /// ([`Self::placed_apart`]), or an instance of one whose framed type instances change
    /// ([`Self::changes_framed_type`])? Staging has to look at each of them.
    pub fn reshapes_inside(&self, n: &Node, to: Target) -> bool {
        !self.moving.is_empty() && self.reshapes_member(n, to, false)
    }

    /// [`Self::reshapes_inside`] for object `n` in the live object. `in_blend` is as in [`Self::keeps_groups`].
    fn reshapes_member(&self, n: &Node, to: Target, in_blend: bool) -> bool {
        any_drawn_member(n, in_blend, &|c, in_blend| self.reshapes_drawn(c, to, in_blend))
    }

    /// [`Self::reshapes_member`] for `n` itself, its opacity mask included.
    fn reshapes_drawn(&self, n: &Node, to: Target, in_blend: bool) -> bool {
        self.reshapes_shown(n, to, ClipGraphics::of_symbol(in_blend))
            || matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.placed_apart(symbol, false) || self.framed.contains(symbol))
            || effects::inline_symbols(n).any(|symbol| self.placed_apart(symbol, false))
            || mask_art(n).is_some_and(|art| self.reshapes_drawn(art, to, false))
            || self.reshapes_member(n, to, in_blend)
    }

    /// Does `n`, art of a symbol with changed parts, show an adjusted or live object that staging leaves as it
    /// is there, with an image that moves in it, or a group that it makes one image of elsewhere
    /// ([`staged_whole`])? The opacity masks in `n` count too.
    fn keeps_parts(&self, n: &Node, to: Target, root: bool) -> bool {
        if !drawn(n, root) {
            return false;
        }
        let kept = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => effects::has_adjustment(n) && self.moves(symbol),
            _ if is_container(n) => staged_whole(n, to) || (effects::has_adjustment(n) && holds_stage(n, to)),
            _ => moves_live_images(n, to),
        };
        kept || mask_art(n).is_some_and(|art| self.keeps_parts(art, to, true))
            || n.children().is_some_and(|ch| ch.iter().any(|c| self.keeps_parts(c, to, false)))
    }

    /// Give the instances in `n`, itself included, and the inline graphics of type whose symbols hold images
    /// that move the names of those symbols with live art ([`add_live_art`]). Those in opacity masks keep
    /// theirs. `true` when any changed.
    pub fn show_live_art(&mut self, n: &mut Node) -> bool {
        if !self.shows_moving(n) {
            return false;
        }
        edit_shown(n, &mut |symbol| {
            if self.moves(symbol) {
                self.wanted.insert(symbol.clone());
                symbol.insert_str(0, &self.prefix);
            }
        });
        for c in n.children_mut().into_iter().flatten() {
            if self.shows_moving(c) {
                self.show_live_art(Arc::make_mut(c));
            }
        }
        true
    }

    /// Is `name` one that [`add_live_art`] gives?
    pub fn is_live_art(&self, name: &str) -> bool {
        !self.prefix.is_empty() && name.starts_with(&self.prefix)
    }

    /// Take the symbols that [`add_live_art`] added out of `out`. The instances and inline graphics of them
    /// that no effect made into other art show the symbols they had.
    pub fn drop_live_art(&self, out: &mut Document) {
        if !out.symbols.iter().any(|s| self.is_live_art(&s.name)) {
            return;
        }
        out.symbols.retain(|s| !self.is_live_art(&s.name));
        let is_live = |n: &Node| {
            matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.is_live_art(symbol))
                || effects::inline_symbols(n).any(|symbol| self.is_live_art(symbol))
        };
        out.edit_nodes_where(is_live, |n| {
            edit_shown(n, &mut |symbol| {
                if self.is_live_art(symbol) {
                    symbol.drain(..self.prefix.len());
                }
            });
        });
    }
}

/// Does the art of instance `n` look different from that of its symbol: in parts, colors or stroke widths of its own
/// ([`changes_symbol_art`]), or through a color adjustment?
fn changes_look(n: &Node) -> bool {
    changes_symbol_art(n) || effects::has_adjustment(n)
}

/// Does `n`, art of a symbol, show type that becomes one image with its painted frame ([`staged_whole`])? The opacity
/// masks in `n` count too.
fn frames_type(n: &Node, to: Target, root: bool) -> bool {
    drawn(n, root)
        && ((matches!(n.kind, NodeKind::Text(_)) && staged_whole(n, to))
            || mask_art(n).is_some_and(|art| frames_type(art, to, true))
            || n.children().is_some_and(|ch| ch.iter().any(|c| frames_type(c, to, false))))
}

/// Mark the type in `art`, the whole art of a symbol, that becomes one image with its painted frame
/// ([`vectorcraft_doc::ImageMarks::with_frame`]).
pub(super) fn mark_framed_type(art: &mut Node, to: Target) {
    if frames_type(art, to, true) {
        edit_with_masks(art, &|_| true, &mut |n| {
            if matches!(n.kind, NodeKind::Text(_)) && staged_whole(n, to) {
                n.extras_mut().image_marks.get_or_insert_default().with_frame = true;
            }
        });
    }
}

/// Run `edit` on the name of the symbol that instance `n` shows, or of each that type `n` shows inline.
fn edit_shown(n: &mut Node, edit: &mut dyn FnMut(&mut String)) {
    match &mut n.kind {
        NodeKind::SymbolInstance { symbol, .. } => edit(symbol),
        NodeKind::Text(t) => t.runs.iter_mut().filter_map(|r| r.inline.as_mut()).for_each(|art| edit(&mut art.symbol)),
        _ => {}
    }
}

/// The art of the enabled opacity mask of `n`, when staging looks at it ([`drawn`]).
fn mask_art(n: &Node) -> Option<&Node> {
    n.extras().mask.as_ref().filter(|m| !m.disabled).map(|m| &*m.art).filter(|art| drawn(art, true))
}

/// Run `edit` throughout `n`, including opacity masks. Skip subtrees where `visit` returns false.
fn edit_with_masks(n: &mut Node, visit: &impl Fn(&Node) -> bool, edit: &mut impl FnMut(&mut Node)) {
    if !visit(n) {
        return;
    }
    edit(n);
    if n.extras().mask.is_some()
        && let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut())
    {
        edit_with_masks(Arc::make_mut(&mut mask.art), visit, edit);
    }
    for c in n.children_mut().into_iter().flatten() {
        edit_with_masks(Arc::make_mut(c), visit, edit);
    }
}

/// `names` and the symbols whose art shows one of them at any depth, `shown_by` naming the symbols whose art
/// holds an instance of each.
fn with_symbols_around(shown_by: &BTreeMap<&str, BTreeSet<&str>>, names: BTreeSet<String>) -> BTreeSet<String> {
    let mut left: Vec<String> = names.iter().cloned().collect();
    let mut found = names;
    while let Some(name) = left.pop() {
        for around in shown_by.get(name.as_str()).into_iter().flatten() {
            if found.insert((*around).to_string()) {
                left.push((*around).to_string());
            }
        }
    }
    found
}

/// The symbols of `d` with an instance that gives a part of the art a fill or stroke
/// ([`symbol_overrides::gives_paint`]), in the art of the files placed in it too.
fn repainted_symbols(d: &Document) -> HashSet<String> {
    fn collect(art: &Node, names: &mut HashSet<String>) {
        walk_with_masks(art, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && symbol_overrides::gives_paint(n)
            {
                names.insert(symbol.clone());
            }
        });
    }

    let mut names = HashSet::new();
    for art in d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(d.patterns.iter().flat_map(|p| &p.art)) {
        collect(art, &mut names);
    }
    let repaints = |art: &Node| {
        let mut found = false;
        walk_with_masks(art, &mut |n| found |= symbol_overrides::gives_paint(n));
        found
    };
    // The art of a file has the names of this document once it is taken out.
    for art in d.placed_files_where(repaints).iter().filter_map(|key| d.placed_file_art(key)) {
        collect(&art, &mut names);
    }
    names
}

/// Which inline graphics of the type in an object count as drawn. Type in a clipping path without a fill or
/// stroke only clips, and draws none.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipGraphics {
    /// All of them: a step of a blend, or an instance with overrides, can paint type that only clips.
    All,
    /// Those of type that does not only clip.
    Painted,
    /// None: the object is in a clipping path that only clips.
    Unpainted,
}

impl ClipGraphics {
    /// Those of art whose type gets other paints than its own when `repainted`.
    fn of_symbol(repainted: bool) -> Self {
        if repainted { Self::All } else { Self::Painted }
    }

    /// The place in `n` of the clipping path whose graphics are left out.
    fn left_out(self, n: &Node) -> Option<usize> {
        if self == Self::Painted { n.unpainted_clip_index() } else { None }
    }

    /// Those of the member at `at` of an object, `clip` being [`Self::left_out`] of the object.
    fn member(self, at: usize, clip: Option<usize>) -> Self {
        if clip == Some(at) { Self::Unpainted } else { self }
    }
}

/// Add to `found` the symbols that `n`, art of a symbol, shows, inline in type too as `graphics` tells. A
/// blend can show its hidden members and paint type that only clips in one of its keys, so all objects in
/// live art count. `in_live`: `n` is in live art. `root`: it is the whole art. `masks`: the art of opacity
/// masks counts too.
fn drawn_symbols<'a>(n: &'a Node, (in_live, root, graphics): (bool, bool, ClipGraphics), masks: bool, found: &mut Vec<&'a str>) {
    if !in_live && !drawn(n, root) {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        found.push(symbol);
    }
    if graphics != ClipGraphics::Unpainted {
        found.extend(effects::inline_symbols(n));
    }
    if masks && let Some(art) = mask_art(n) {
        drawn_symbols(art, (false, true, ClipGraphics::Painted), masks, found);
    }
    let in_live = in_live || vectorcraft_doc::live::is_live(n);
    let clip = if in_live { None } else { graphics.left_out(n) };
    for (at, c) in n.children().into_iter().flatten().enumerate() {
        drawn_symbols(c, (in_live, false, graphics.member(at, clip)), masks, found);
    }
}

/// Is `holds` true for a member of `n` that staging looks at ([`drawn`])? The steps of a blend can show hidden
/// members ([`shows_hidden_members`]), so those count there. `in_blend`: a blend around `n` can show its hidden
/// members. `holds` also gets whether `n` or a blend around it can.
fn any_drawn_member(n: &Node, in_blend: bool, holds: &dyn Fn(&Node, bool) -> bool) -> bool {
    let hidden = shows_hidden_members(n, in_blend);
    n.children().into_iter().flatten().any(|c| (hidden || drawn(c, false)) && holds(c, hidden))
}

/// Does staging look at `n`, or at what it draws? `root`: it is the whole art of a symbol.
fn drawn(n: &Node, root: bool) -> bool {
    (root || n.visible) && n.opacity > 0.0 && !matches!(n.kind, NodeKind::Layer { template: true, .. })
}

/// Do the own effects, fills or strokes of group or layer `n` change more of an image in it than its place,
/// as a Transform effect does?
fn reshapes_members(n: &Node) -> bool {
    reshapes_art(n) || (effects::draws_members(n) && n.appearance.items.iter().any(effects::paints))
}

/// [`reshapes_members`] for the effects of `n` alone.
fn reshapes_art(n: &Node) -> bool {
    effects::draws_members(n) && (effects::has_pathfinder(n) || has_reshaping_effects(n))
}

/// Does `n` have a visible geometry effect of its own other than Transform?
fn has_reshaping_effects(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.id != "distort.transform" && effects::has_geometry(std::slice::from_ref(e)))
}

/// The symbols, with the names they had, whose live art the objects that staging has looked at show
/// ([`StagedSymbols::show_live_art`]), and those that this art shows in turn. The opacity masks in the art are
/// staged with the effects of the groups in them, at the size of the symbol: an object shows the live art to
/// effects of its own, which do not reshape those masks before their images. `out` still has the definitions
/// as they were.
pub(super) fn live_art(out: &mut Document, report: &mut FlattenReport) -> Vec<(String, Symbol)> {
    let mut made = vec![];
    let mut done = HashSet::new();
    while let Some(name) = report.symbols.wanted.pop_first() {
        let Some(mut symbol) = out.symbols.iter().find(|s| s.name == name).cloned() else { continue };
        if !done.insert(name.clone()) {
            continue;
        }
        report.in_definition(false, &name, |report| {
            let art = Arc::make_mut(&mut symbol.art);
            staged_masks(out, art, report);
            report.symbols.show_live_art(art);
        });
        symbol.name.insert_str(0, &report.symbols.prefix);
        made.push((name, symbol));
    }
    made
}

/// Add the symbols that [`live_art`] made to `out`, each placed as the symbol it comes from.
pub(super) fn add_live_art(out: &mut Document, made: Vec<(String, Symbol)>) {
    if made.is_empty() {
        return;
    }
    let source = out.clone();
    for (name, symbol) in made {
        out.copy_symbol_placement(&source, &name, &symbol.name);
        out.symbols.push(symbol);
    }
}
