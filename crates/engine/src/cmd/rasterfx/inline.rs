//! Staging of the inline graphics of type that show symbols which leave their images to each instance
//! ([`StagedSymbols::placed_apart`](super::symbols::StagedSymbols::placed_apart)).
//!
//! Type shows a graphic by the name of its symbol, so its art cannot take the place of the graphic as it does
//! that of an instance. The graphic gets a symbol of its own: the art as the type places it, staged, and taken
//! back to symbol space. Graphics at the same scale and angle share it when their art moves together or
//! they occupy the same position.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::{Document, InlinePlacement, Node, NodeKind};
use vectorcraft_render::effects;

use super::report::{FlattenReport, KeptPlates};
use super::{hidden, holds_raster_clip, reserve_stage_images, staged};

/// The symbols that staging has made for inline graphics.
#[derive(Default)]
pub(super) struct StagedGraphics {
    made: HashMap<Key, StagedGraphic>,
    /// Whether each source moves together under inline placement, by address. Keeps the art alive so its address stays unique.
    inline_moves: HashMap<usize, (Arc<Node>, bool)>,
    /// The names of the symbols in the order staging adds them.
    order: Vec<String>,
    /// Their names.
    names: HashSet<String>,
    /// Names reserved by symbol definitions, instances, and inline graphics, plus names used for generated symbols.
    taken: HashSet<String>,
}

/// The symbol made for an inline graphic.
struct StagedGraphic {
    name: String,
    /// How many places its images take from the staging limits.
    placements: usize,
}

impl StagedGraphics {
    /// Is `name` the symbol of an inline graphic, whose art is staged?
    pub fn is_staged(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// How many symbols are made so far.
    pub fn checkpoint(&self) -> usize {
        self.order.len()
    }

    /// Forget the symbols made since `checkpoint`, which no object shows, and take them out of `out`: the
    /// limits have what they took again.
    fn forget_since(&mut self, checkpoint: usize, out: &mut Document) {
        let dropped: HashSet<String> = self.order.drain(checkpoint.min(self.order.len())..).collect();
        if !dropped.is_empty() {
            self.made.retain(|_, graphic| !dropped.contains(&graphic.name));
            self.names.retain(|name| !dropped.contains(name));
            out.drop_inline_symbols(|name| dropped.contains(name));
        }
    }

    /// Add the symbol with the art `art` to `out` for graphics of `symbol`, and return its name.
    fn add(&mut self, out: &mut Document, symbol: &str, art: Node) -> String {
        if self.taken.is_empty() {
            self.taken = effects::reserved_symbol_names(out);
        }
        let name = vectorcraft_doc::name_symbol_copy(symbol, &mut self.taken);
        out.add_inline_symbol(symbol, &name, art);
        self.names.insert(name.clone());
        self.order.push(name.clone());
        name
    }
}

/// What the staged art of an inline graphic depends on.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    symbol: String,
    /// The symbols whose placed art is around the type.
    around: Vec<String>,
    placement: [u64; 6],
    plates: KeptPlates,
    groups_live: bool,
}

/// Drop the symbols made for inline graphics since `checkpoint` ([`StagedGraphics::checkpoint`]), with the
/// opacity masks prepared so far, whose art can show them.
pub(super) fn forget_graphics_since(checkpoint: usize, out: &mut Document, report: &mut FlattenReport) {
    if report.symbols.graphics.checkpoint() > checkpoint {
        report.symbols.graphics.forget_since(checkpoint, out);
        report.clear_prepared_masks();
    }
}

/// Give the inline graphics of type `n` that show a symbol whose images are made for each instance
/// symbols with those images. `true` when one changed. A graphic stays as it is where an instance would:
/// inside the art of its own symbol, and where the art or its images pass the staging limits, which is
/// recorded for the warning.
pub(super) fn staged_graphics(out: &mut Document, n: &mut Node, report: &mut FlattenReport) -> bool {
    let apart = |report: &FlattenReport, symbol: &str| {
        report.symbols.placed_apart(symbol, report.groups_live) && !report.placed_symbols.iter().any(|around| around == symbol)
    };
    if report.keeps_parts || report.placed_symbols.len() >= MAX_DEPTH || !effects::inline_symbols(n).any(|symbol| apart(report, symbol)) {
        return false;
    }
    let text: &Node = n;
    let made = effects::with_own_inline_symbols(out, text, &mut |out, symbol, placement| {
        if !placement.can_take_back() || !apart(report, symbol) {
            return None;
        }
        let source = out.symbols.iter().find(|s| s.name == symbol)?.art.clone();
        let moves = report
            .symbols
            .graphics
            .inline_moves
            .entry(Arc::as_ptr(&source) as usize)
            .or_insert_with(|| (source.clone(), effects::inline_art_moves(out, &source)))
            .1;
        let key = Key {
            symbol: symbol.to_owned(),
            around: report.placed_symbols.clone(),
            placement: effects::inline_placement_key(placement, moves),
            plates: report.kept_plates(),
            groups_live: report.groups_live,
        };
        let places = report.live_raster.placements;
        if let Some(graphic) = report.symbols.graphics.made.get(&key) {
            // The images are shared, and each graphic places them once more.
            let Some(left) = places.checked_sub(graphic.placements) else {
                report.record_staging_fallback(text);
                return None;
            };
            report.live_raster.placements = left;
            return Some(graphic.name.clone());
        }
        let (_, lost, fallbacks) = report.checkpoint();
        let art = staged_symbol_art(out, text, symbol, &source, placement, report)?;
        let name = report.symbols.graphics.add(out, symbol, art);
        if report.mask_definitions.contains(symbol) {
            report.mask_definitions.insert(name.clone());
        }
        let placements = places.saturating_sub(report.live_raster.placements);
        // What was recorded counts with this type alone, so other type records its own.
        let (_, lost_now, fallbacks_now) = report.checkpoint();
        if (lost_now, fallbacks_now) == (lost, fallbacks) {
            report.symbols.graphics.made.insert(key, StagedGraphic { name: name.clone(), placements });
        }
        Some(name)
    });
    match made {
        Some(made) => {
            *n = made;
            true
        }
        None => false,
    }
}

/// [`staged_graphics`] for the type in `clip`, a clipping path that paints or a piece of one: it draws its
/// inline graphics with its paint. Type or pieces whose own effects reshape the images in the symbols they
/// show get the live art of those symbols ([`StagedSymbols::show_live_art`](super::symbols::StagedSymbols::show_live_art)).
pub(super) fn staged_clip_graphics(out: &mut Document, clip: &mut Node, report: &mut FlattenReport) -> bool {
    if !hidden::written(clip) {
        return false;
    }
    let checkpoint = report.checkpoint();
    let live = report.groups_live;
    report.groups_live |= clip.opacity <= 0.0;
    let changed = if report.symbols.reshapes_own_art(clip) || report.symbols.reshapes_nested(clip) {
        report.symbols.show_live_art(clip)
    } else if matches!(clip.kind, NodeKind::Text(_)) {
        staged_graphics(out, clip, report)
    } else {
        let mut changed = false;
        for piece in clip.children_mut().into_iter().flatten() {
            changed |= staged_clip_graphics(out, Arc::make_mut(piece), report);
        }
        changed
    };
    report.groups_live = live;
    report.attribute_since(checkpoint, clip);
    changed
}

/// The art of `symbol` staged as type `n` places it by `placement`, in symbol space. `None` when it stays as
/// it is.
fn staged_symbol_art(
    out: &mut Document,
    n: &Node,
    symbol: &str,
    source: &Node,
    placement: InlinePlacement,
    report: &mut FlattenReport,
) -> Option<Node> {
    if holds_raster_clip(source) {
        return None;
    }
    // The art becomes that of a symbol.
    let _resources = hidden::WrittenHidden::in_resources();
    let objects = source.count_with_masks();
    let mut budget = report.live_raster;
    let mut art = source.clone();
    placement.place(&mut art);
    if objects > report.live_left || reserve_stage_images(out, &art, 1, report.spot_plates.as_ref(), &mut budget).is_none() {
        report.record_staging_fallback(n);
        return None;
    }
    report.live_left -= objects;
    report.live_raster = budget;

    report.placed_symbols.push(symbol.to_owned());
    let knocked_out = std::mem::replace(&mut report.knocked_out, false);
    let made = report.in_instance(n.id, |report| staged(out, &art, report));
    report.knocked_out = knocked_out;
    report.placed_symbols.pop();
    made.and_then(|mut art| placement.take_back(&mut art).then_some(art))
}
