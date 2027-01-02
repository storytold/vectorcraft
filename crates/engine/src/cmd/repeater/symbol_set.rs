//! Convert to Symbol Set: a Repeater as a symbol set, a group of symbol instances that the
//! symbolism tools change.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::RepeatKind;
use vectorcraft_doc::swatches::{walk_with_masks, walk_with_masks_once};
use vectorcraft_doc::{AppearanceItem, Document, FillLayer, Node, NodeId, NodeKind, SymbolRegistration};
use vectorcraft_flatten::repeats::past_expansion_limit;
use vectorcraft_render::effects::settle_object_pieces;

use super::super::brushsym::{DEFAULT_SPRAY_DENSITY, SYMBOL_SET, normalize, place_xf, record_set_density, store_symbol};
use super::super::object::{check_mask_objects, shared_mask_objects};
use super::super::pathops::Beside;
use super::super::patterncmds::{RepeatExpansion, editable_repeats, has_repeat, is_repeater, selected_repeats};
use super::super::shaper::editing_layer;
use super::super::threads;
use super::super::{CommandSpec, Result, Session, bad, cmd};
use super::repeaters;
use super::sources::read;
use crate::EngineError;

const CONVERT: &str = "object.repeater.toSymbolSet";
const LABEL: &str = "Convert to Symbol Set";

pub(super) fn specs() -> [CommandSpec; 1] {
    [cmd!(
        "object.repeater.toSymbolSet",
        "Convert to Symbol Set",
        ["Object", "Repeat"],
        None,
        "{ids?: Repeaters (default: the selected ones)} replace each Repeater by a symbol set, a group named Symbol Set that holds one symbol instance per copy of each shape, where the copy was, for the symbolism tools to change. A shape that is not a symbol instance becomes a new symbol of the document, named after the shape, with a number when a symbol has that name; a symbol instance keeps its symbol, and a shape without bounds is left out. A Repeat in a shape becomes its copies in the symbol, a blend with a Repeat in a key becomes its steps, and an envelope with one in its content becomes the art it draws. The boundary stays as a hidden object directly behind the set, or behind the outermost object the set is in; none is kept in the art of a symbol, pattern or opacity mask being edited. In a Template Repeater, the set of a named Repeater is in a group with that name. With Clipped Content on, the Repeater becomes a clip group that holds the boundary, unpainted, and the set. One undo step; a Repeater that draws no copies, that clips other art, that samples colors and has another that samples colors in the shapes it draws, or that turns or flips copies of a shape with a Grid or Radial Repeat or a blend of a Repeat, or stretches or skews copies of one with any Repeat, or a call that places more objects than one Expand Repeat may place, or whose copies of opacity masks, one for each object that shares a mask and for each copy that a Repeat in a shape draws, would hold more than 250,000 objects after the first copy of each mask, is an error → {ids: the sets, selected; symbols: names of the new symbols}",
        has_repeater,
        convert
    )]
}

fn has_repeater(s: &Session) -> std::result::Result<(), String> {
    has_repeat(s)?;
    if selected_repeats(s).into_iter().any(|r| is_repeater(s, r)) { Ok(()) } else { Err("select a Repeater".into()) }
}

fn convert(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = editable_repeats(s, repeaters(s, p, CONVERT)?, CONVERT)?;
    if ids.is_empty() {
        return Err(bad(CONVERT, "select a Repeater"));
    }
    let doc = &s.doc()?.doc;
    if ids.iter().any(|id| super::super::flatten::in_clipping_path(doc, *id)) {
        return Err(bad(CONVERT, "a clipping path can't become a symbol set: select the clip group, or release its mask"));
    }
    // The expansion of the Repeats in the shapes goes through a shared opacity mask once for each object that has it, also
    // in a shape that makes no symbol.
    let shapes = ids.iter().filter_map(|id| match &doc.node(*id)?.kind {
        NodeKind::Repeat(spec) => Some(spec.repeated()),
        _ => None,
    });
    let shapes = shapes.flatten().map(|shape| &**shape).filter(|shape| !is_instance(shape));
    if shared_mask_objects(shapes) > vectorcraft_doc::live::max_generated() {
        return Err(past_expansion_limit(LABEL));
    }
    let (sets, symbols) = s.edit_with_placed_backdrops(LABEL, |d, sel, placed| {
        let threaded = threads::frames(d);
        let mut work = RepeatExpansion::new(placed);
        let mut symbols = SymbolNames::new(d);
        let mut masks = MaskCopies::default();
        let mut sets = vec![];
        let mut boundaries: Vec<(NodeId, Vec<Node>)> = vec![];
        d.keep_envelope_sources(&ids, |d| -> Result<()> {
            let mut converted = Beside::replacing(d, &ids);
            for id in &ids {
                let (set, mut node, boundary) = symbol_set(d, *id, &mut work, &mut symbols, &mut masks)?;
                // A Repeater in a clipping path is refused above.
                settle_object_pieces(d, &mut node, false);
                sets.push(set);
                converted.put(d, *id, vec![node])?;
                let Some(boundary) = boundary else { continue };
                // The art of a symbol, a pattern or an opacity mask is everything on its editing layer, and
                // a hidden object there would still count in its bounds. So no boundary is kept.
                if editing_layer(d).is_some_and(|layer| d.ancestry(*id).is_some_and(|ancestry| ancestry.contains(&layer))) {
                    continue;
                }
                let object = outermost(d, *id);
                match boundaries.iter_mut().find(|(behind, _)| *behind == object) {
                    Some((_, kept)) => kept.push(boundary),
                    None => boundaries.push((object, vec![boundary])),
                }
            }
            converted.finish(d)?;
            d.insert_below(boundaries)?;
            Ok(())
        })?;
        threads::leave_threads(d, &threaded);
        record_set_density(d, &sets, DEFAULT_SPRAY_DENSITY);
        sel.set(sets.iter().copied());
        Ok((sets, symbols.made))
    })?;
    Ok(json!({ "ids": sets.iter().map(|id| id.0).collect::<Vec<_>>(), "symbols": symbols }))
}

/// What Repeater `id` becomes: the id of the symbol set, the object that goes in the Repeater's place
/// (the set, or the group around it) and, unless that object holds it, the boundary. The
/// Repeater did not draw its boundary, so it is hidden. The names of the symbols the shapes become
/// are added to `symbols`, and the opacity masks in them to `masks`.
fn symbol_set(
    d: &mut Document,
    id: NodeId,
    work: &mut RepeatExpansion,
    symbols: &mut SymbolNames,
    masks: &mut MaskCopies,
) -> Result<(NodeId, Node, Option<Node>)> {
    let spec = read(d, id, CONVERT)?;
    let mut repeater = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    repeater.knockout = vectorcraft_doc::live::group_knockout(&repeater, crate::cmd::live::in_knockout_group(d, id));
    let _marks = super::super::intertwine::marks_around(d, id);
    // The copies of an inner Repeater keep the colors it samples, but an instance colors all its art.
    if spec.samples_colors() && spec.drawn_art(Some(d)).iter().any(|source| holds_sampling(source)) {
        return Err(EngineError::Other(format!(
            "{LABEL}: a Repeater that samples colors can't be converted with one that samples colors in its shapes"
        )));
    }
    let mut drawn = vec![];
    // The symbols of the shapes that hold a Repeat, with the transforms that put the art in place and
    // whether the layout of a Repeat in it does not turn with it.
    let mut laid_out: HashMap<String, (Affine, bool)> = HashMap::new();
    for source in spec.repeated() {
        let instance = symbol_source(d, source, work, symbols, masks)?;
        if let NodeKind::SymbolInstance { symbol, xf } = &instance.kind
            && !is_instance(source)
            && holds_repeat(source, |_| true)
        {
            laid_out.insert(symbol.clone(), (*xf, holds_level_layout(source)));
        }
        drawn.push(instance);
    }
    // Expand's copies: a group of the instances for each copy, with the clipping path when the
    // Repeater is clipped.
    let mut group = work.copies_drawing(d, &repeater, drawn, LABEL)?;
    let clip_at = group.clipping_path_index();
    let mut copies = group.children_mut().map(std::mem::take).unwrap_or_default();
    let clip = clip_at.map(|at| copies.remove(at));
    let mut instances: Vec<Arc<Node>> = copies.iter().filter_map(|copy| copy.children()).flatten().filter(|n| is_instance(n)).cloned().collect();
    if instances.is_empty() {
        return Err(EngineError::Other(format!("{LABEL}: the Repeater draws no copies")));
    }
    drop(copies);
    // A Repeat lays its copies out again when it is stretched or skewed, and a Grid or Radial Repeat
    // or a blend of Repeats when it is turned or flipped too. The copies in a symbol follow the instance.
    for instance in &instances {
        let NodeKind::SymbolInstance { symbol, xf } = &instance.kind else { continue };
        let Some((placed, level)) = laid_out.get(symbol) else { continue };
        let moved = *xf * placed.inverse();
        if !scales_evenly(moved) {
            return Err(EngineError::Other(format!(
                "{LABEL}: a Repeater that stretches or skews its copies can't be converted with a Repeat in its shapes: expand that Repeat first"
            )));
        }
        if *level && !stays_level(moved) {
            return Err(EngineError::Other(format!(
                "{LABEL}: a Repeater that turns or flips its copies can't be converted with a Grid or Radial Repeat, or a blend of a Repeat, in its shapes: expand that object first"
            )));
        }
    }
    stain_sampled(d, &mut instances);
    if let Some(clip) = clip {
        let mut set = Node::group(d.alloc_id(), instances);
        set.name = Some(SYMBOL_SET.into());
        let set_id = set.id;
        if let Some(children) = group.children_mut() {
            let set = Arc::new(set);
            *children = if clip_at == Some(0) { vec![clip, set] } else { vec![set, clip] };
        }
        return Ok((set_id, group, None));
    }
    if let Some(children) = group.children_mut() {
        *children = instances;
    }
    let name = group.name.replace(SYMBOL_SET.into());
    // A Template Repeater places its shapes by name, so there the set is in a group with the
    // Repeater's name.
    let parent = d.parent_of(id).and_then(|p| d.node(p));
    if name.is_some() && parent.is_some_and(|p| matches!(&p.kind, NodeKind::Repeat(outer) if outer.template_layout())) {
        group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
        group.name = name;
    }
    let boundary = spec.boundary().map(|boundary| {
        let mut boundary = (**boundary).clone();
        boundary.visible = false;
        boundary
    });
    Ok((id, group, boundary))
}

/// The object directly in a layer that `id` is in, or `id` itself. A Repeater's boundary goes behind
/// it: a hidden object in a group still counts in the group's bounds, and in a blend or another
/// Repeater it would be one more key or shape.
fn outermost(d: &Document, id: NodeId) -> NodeId {
    let ancestry = d.ancestry(id).unwrap_or_default();
    ancestry.into_iter().find(|a| d.node(*a).is_some_and(|n| !n.is_layer())).unwrap_or(id)
}

/// What each copy of `source` draws in the set: a symbol instance as it is, and other art as an
/// instance, where the art is, of a new symbol of it. Art without bounds draws nothing, so it gives
/// an empty group, which the set leaves out. The Repeats in the art become their copies, because the
/// uneven scale of a symbol's art would change the layout of a live Repeat. An error when the opacity masks
/// in the symbols are over the limit of `masks`.
fn symbol_source(
    d: &mut Document,
    source: &Arc<Node>,
    work: &mut RepeatExpansion,
    symbols: &mut SymbolNames,
    masks: &mut MaskCopies,
) -> Result<Arc<Node>> {
    if is_instance(source) {
        return Ok(source.clone());
    }
    let mut art = (**source).clone();
    let mut mask_sources = vec![];
    mark_masks(&mut art, &mut HashMap::new(), &mut mask_sources);
    threads::keep_shown_text(d, &mut art);
    let had = d.symbols.len();
    work.expand_nested(d, &mut art, LABEL)?;
    // An envelope brings in the symbols that its placed documents show.
    symbols.taken.extend(d.symbols.iter().skip(had).map(|s| s.name.clone()));
    if art.geometric_bounds().is_none() {
        return Ok(Arc::new(Node::group(NodeId(0), vec![])));
    }
    masks.add(&art, &mask_sources)?;
    unmark_masks(&mut art, &mask_sources);
    link_masks(&mut art);
    // The instance is hidden or locked in place of the art, which other instances draw too.
    let (visible, locked) = (std::mem::replace(&mut art.visible, true), std::mem::replace(&mut art.locked, false));
    let (art, size, center) = normalize(d, art)?;
    let base = source.name.as_deref().map(str::trim).filter(|name| !name.is_empty()).unwrap_or("New Symbol");
    let name = symbols.unique(base);
    // The copies of a Repeat in the art are not in the document, so storing the art does not find their
    // densities.
    let densities = d.set_densities_in([&art]);
    store_symbol(d, &art, &name, size);
    if let Some(stored) = d.symbols.last().map(|s| Arc::clone(&s.art)) {
        d.carry_set_densities(&art, &stored, &densities);
    }
    let xf = place_xf(center, size, SymbolRegistration::CENTER);
    let mut instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.clone(), xf });
    (instance.visible, instance.locked) = (visible, locked);
    symbols.made.push(name);
    Ok(Arc::new(instance))
}

/// Counts the copies of opacity masks in the new symbols. Each object in a symbol gets its own copy of a mask
/// that objects share, and so does each copy that a Repeat in a shape draws.
#[derive(Default)]
struct MaskCopies {
    /// The art of the masks of the shapes that a symbol has, by its address. It is held, so no other art gets
    /// that address.
    first: HashMap<*const Node, Arc<Node>>,
    /// How many objects the copies of each mask after the first hold, for all the masks.
    objects: usize,
    /// How many objects each mask in the symbols that is of no shape holds, as the masks of a placed document in
    /// an envelope are. Masks of one size count as copies of one mask.
    other_sizes: HashSet<usize>,
}

impl MaskCopies {
    /// Adds the masks in `art`, whose marks ([`mark_masks`]) are places in `sources`. An error when the copies
    /// counted hold too many objects ([`check_mask_objects`]).
    fn add(&mut self, art: &Node, sources: &[Arc<Node>]) -> Result<()> {
        // The copies of masks that objects in `art` still share, and below the other masks in it.
        let mut copies = shared_mask_objects([art]);
        let mut seen = HashSet::new();
        walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
            let Some(mask) = n.extras().mask.as_deref().filter(|mask| seen.insert(Arc::as_ptr(&mask.art))) else { return };
            let mut size = 0usize;
            mask.art.walk(&mut |_| size += 1);
            let first = match marked_source(&mask.art, sources) {
                Some(source) => self.first.insert(Arc::as_ptr(source), Arc::clone(source)).is_none(),
                None => self.other_sizes.insert(size),
            };
            if !first {
                copies = copies.saturating_add(size);
            }
        });
        self.objects = self.objects.saturating_add(copies);
        check_mask_objects(self.objects)
    }
}

/// The name that [`mark_masks`] gives the art of a mask at `place` in its sources. The address of `source`, which
/// stays in memory, tells it from a name in the document.
fn mask_mark(source: &Arc<Node>, place: usize) -> String {
    format!("\0mask {:p} {place}", Arc::as_ptr(source))
}

/// Adds the art of each opacity mask in `n` to `sources`, and names the root of the art in `n` after its place
/// there. The name stays on each copy that a Repeat or an envelope makes of the art, where the id changes. `marked`
/// has the named art by the address of its source, so objects that share a mask still do.
fn mark_masks(n: &mut Node, marked: &mut HashMap<*const Node, Arc<Node>>, sources: &mut Vec<Arc<Node>>) {
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        let source = Arc::clone(&mask.art);
        mask.art = match marked.get(&Arc::as_ptr(&source)) {
            Some(art) => Arc::clone(art),
            None => {
                let mut art = Node::clone(&source);
                art.name = Some(mask_mark(&source, sources.len()));
                sources.push(Arc::clone(&source));
                mark_masks(&mut art, marked, sources);
                let art = Arc::new(art);
                marked.insert(Arc::as_ptr(&source), Arc::clone(&art));
                art
            }
        };
    }
    for child in n.children_mut().into_iter().flatten() {
        mark_masks(Arc::make_mut(child), marked, sources);
    }
}

/// The mask art in `sources` that [`mark_masks`] named `n` after.
fn marked_source<'a>(n: &Node, sources: &'a [Arc<Node>]) -> Option<&'a Arc<Node>> {
    let name = n.name.as_deref().filter(|name| name.starts_with('\0'))?;
    let place = name.rsplit(' ').next()?.parse::<usize>().ok()?;
    sources.get(place).filter(|source| name == mask_mark(source, place))
}

/// Gives the art that [`mark_masks`] named, in `n` and its opacity masks, the name it has in `sources`.
fn unmark_masks(n: &mut Node, sources: &[Arc<Node>]) {
    if let Some(source) = marked_source(n, sources) {
        n.name = source.name.clone();
    }
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        unmark_masks(Arc::make_mut(&mut mask.art), sources);
    }
    for child in n.children_mut().into_iter().flatten() {
        unmark_masks(Arc::make_mut(child), sources);
    }
}

/// The names of the new symbols, given as [`Document::unique_symbol_name`] gives them, without
/// looking at every symbol for each number.
struct SymbolNames {
    made: Vec<String>,
    taken: HashSet<String>,
    /// The next number to try after each name that was taken.
    next: HashMap<String, usize>,
}

impl SymbolNames {
    fn new(d: &Document) -> Self {
        Self { made: vec![], taken: d.symbols.iter().map(|s| s.name.clone()).collect(), next: HashMap::new() }
    }

    /// `base`, or the first free "`base` N" (N from 2) when a symbol already has that name.
    fn unique(&mut self, base: &str) -> String {
        let mut name = base.to_string();
        if self.taken.contains(&name) {
            let next = self.next.entry(name.clone()).or_insert(2);
            while self.taken.contains(&name) {
                name = format!("{base} {next}");
                *next += 1;
            }
        }
        self.taken.insert(name.clone());
        name
    }
}

/// Whether `n` is or holds a Repeater whose copies take sampled colors. Opacity masks don't count: a
/// sampled color leaves them as they are.
fn holds_sampling(n: &Node) -> bool {
    let mut found = false;
    n.walk(&mut |n| found |= matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors()));
    found
}

/// Whether `n` is or holds a Repeat of a kind that `is` accepts, the art of opacity masks included.
fn holds_repeat(n: &Node, is: impl Fn(&RepeatKind) -> bool) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| found |= matches!(&n.kind, NodeKind::Repeat(spec) if is(&spec.kind)));
    found
}

/// Whether `xf` scales by the same amount in every direction, to within rounding. It may turn and
/// flip.
fn scales_evenly(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (across, down) = (a.hypot(b), c.hypot(d));
    (across - down).abs() <= 1e-6 * across && (a * c + b * d).abs() <= 1e-6 * across * down
}

/// Whether `n` holds a Repeat that is placed from page axes, which don't turn with it: a Grid
/// Repeat keeps its rows level, a Radial Repeat keeps its start angle and direction, and a blend
/// fits the steps between a Repeat and another key to their page boxes.
fn holds_level_layout(n: &Node) -> bool {
    let mut found = holds_repeat(n, |kind| matches!(kind, RepeatKind::Grid { .. } | RepeatKind::Radial { .. }));
    walk_with_masks(n, &mut |n| {
        found |= matches!(&n.kind, NodeKind::Blend { children, .. } if children.iter().any(|key| holds_repeat(key, |_| true)));
    });
    found
}

/// Whether `xf` neither turns nor flips, to within rounding. A copy scaled to nothing does neither.
fn stays_level(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    a >= 0.0 && d >= 0.0 && b.abs() <= 1e-6 * a && c.abs() <= 1e-6 * d
}

fn is_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// Link the opacity masks in `n`: a Repeater's copies take their unlinked masks along, and a symbol
/// instance moves only the linked masks of its art.
fn link_masks(n: &mut Node) {
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        mask.linked = true;
        link_masks(Arc::make_mut(&mut mask.art));
    }
    for child in n.children_mut().into_iter().flatten() {
        link_masks(Arc::make_mut(child));
    }
}

/// Give the instances that draw a color sampled under the boundary that color as a stain in full,
/// so the Symbol Stainer and the Symbol Styler change it. An instance whose symbol a stain does not
/// color in full, or that has a stain or part changes already, keeps the sampled color over them.
fn stain_sampled(d: &Document, instances: &mut [Arc<Node>]) {
    let mut stainable: HashMap<String, bool> = HashMap::new();
    for instance in instances {
        let NodeKind::SymbolInstance { symbol, .. } = &instance.kind else { continue };
        let extras = instance.extras();
        let Some(color) = extras.repeater_color.as_deref() else { continue };
        if !instance.appearance.items.is_empty() || !extras.symbol_overrides.is_empty() {
            continue;
        }
        let full = match stainable.get(symbol) {
            Some(full) => *full,
            None => {
                let full = d.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| stains_in_full(&s.art));
                *stainable.entry(symbol.clone()).or_insert(full)
            }
        };
        if !full {
            continue;
        }
        let stain = FillLayer::new(color.clone());
        let instance = Arc::make_mut(instance);
        instance.appearance.items.insert(0, AppearanceItem::Fill(stain));
        if let Some(extras) = instance.extras_if_any() {
            extras.repeater_color = None;
        }
    }
}

/// Whether a stain in full gives every paint of `art` the color of the stain: art of paths, type,
/// gradient meshes and groups of them, painted with solid colors and without brushes.
fn stains_in_full(art: &Node) -> bool {
    let solid = |paint: &Paint| matches!(paint, Paint::Solid { .. } | Paint::None);
    let items = |items: &[AppearanceItem]| {
        items.iter().all(|item| match item {
            AppearanceItem::Fill(fill) => solid(&fill.paint),
            AppearanceItem::Stroke(stroke) => solid(&stroke.paint) && stroke.brush.is_none(),
        })
    };
    items(&art.appearance.items)
        && match &art.kind {
            NodeKind::Path { .. } | NodeKind::Mesh(_) => true,
            NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => children.iter().all(|child| stains_in_full(child)),
            NodeKind::Text(text) => {
                let runs = || text.runs.iter().all(|run| run.inline.is_none() && solid(&run.style.fill) && solid(&run.style.stroke));
                text.type_path_paint.as_deref().is_none_or(|path| items(&path.items)) && runs()
            }
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy scaled to nothing is neither stretched nor turned, and a turned or flipped one is not level.
    #[test]
    fn placements_are_told_apart() {
        for (xf, even, level) in [
            (Affine::translate((5.0, 3.0)) * Affine::scale(0.5), true, true),
            (Affine::scale(0.0), true, true),
            (Affine::rotate(std::f64::consts::FRAC_PI_2), true, false),
            (Affine::rotate(std::f64::consts::PI), true, false),
            (Affine::FLIP_X, true, false),
            (Affine::scale_non_uniform(2.0, 1.0), false, true),
            (Affine::skew(0.5, 0.0), false, false),
        ] {
            assert_eq!((scales_evenly(xf), stays_level(xf)), (even, level), "{xf:?}");
        }
    }
}
