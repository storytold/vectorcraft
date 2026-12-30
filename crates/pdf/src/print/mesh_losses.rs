//! Finds the pieces of expanded gradient meshes whose inks the plates of a separation cannot print.

use std::collections::BTreeSet;

use vectorcraft_color::Paint;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_doc::inks::spot_color;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind};

use super::plates::{converted_spots, used_placed_art_with_brushes};
use super::{OutputMode, PrintSettings};

/// The warning for expanded mesh pieces that print without a spot ink that the mesh mixes.
pub(crate) const MESH_INKS_LOST: &str = "expanded gradient meshes that mix a spot color with other colors are exported without the spot ink there";

/// Whether art that `doc`, prepared for separations with `set`, prints comes from a gradient mesh
/// that mixes an ink with a plate of its own, and is without that ink: a piece in another color
/// than the mesh gave it ([`vectorcraft_doc::MeshInks::of`]), or art made of such pieces
/// ([`vectorcraft_doc::NodeExtras::mesh_ink_sources`]). For In-RIP Separations, the writers
/// report the paths themselves, and only other art counts here.
pub(super) fn loses_mesh_inks(doc: &Document, set: &PrintSettings) -> bool {
    let converted = converted_spots(doc, set);
    let mut plated: BTreeSet<String> = doc.spot_ink_names().into_iter().filter(|name| !converted.contains(name)).collect();
    if plated.is_empty() {
        return false;
    }
    if plated.iter().any(|name| spot_color(doc, name).is_some()) {
        plated.insert(REGISTRATION.to_string());
    }
    let paths = set.output.mode == OutputMode::Separations;
    let placed = used_placed_art_with_brushes(doc);
    let mut waiting: Vec<&Node> = doc.layers.iter().chain(placed.iter().map(|(_, art)| art)).filter(|n| n.visible).map(|n| &**n).collect();
    let (mut symbols, mut patterns) = (BTreeSet::new(), BTreeSet::new());
    while let Some(n) = waiting.pop() {
        if (paths || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })) && loses(n, &plated) {
            return true;
        }
        waiting.extend(n.children().into_iter().flatten().filter(|c| c.visible).map(|c| &**c));
        let (instance, runs) = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => (Some(symbol.as_str()), &[][..]),
            NodeKind::Text(t) => (None, t.runs.as_slice()),
            _ => (None, &[][..]),
        };
        for name in instance.into_iter().chain(runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.as_str())) {
            if symbols.insert(name) {
                // An instance draws the art of its symbol whether or not the root of the art is shown.
                waiting.extend(doc.symbol(name).map(|s| &*s.art));
            }
        }
        for paint in node_paints(n).chain(override_paints(n)) {
            if let Paint::Pattern { pattern, .. } = paint
                && patterns.insert(pattern.as_str())
            {
                waiting.extend(doc.pattern(pattern).into_iter().flat_map(|p| &p.art).filter(|n| n.visible).map(|n| &**n));
            }
        }
    }
    false
}

/// Whether `n` itself is without one of the inks `plated` that its mesh mixes.
fn loses(n: &Node, plated: &BTreeSet<String>) -> bool {
    let mut kept = false;
    for item in &n.appearance.items {
        let AppearanceItem::Fill(fill) = item else { continue };
        let Some(inks) = fill.mesh_inks.as_ref().filter(|_| fill.visible) else { continue };
        if inks.of(&fill.paint).is_some() {
            kept = true;
        } else if inks.links(|name| plated.contains(name)) {
            return true;
        }
    }
    !kept && n.extras().mesh_ink_sources.iter().flat_map(|s| s.iter()).any(|(_, name)| name.as_ref().is_some_and(|name| plated.contains(name)))
}
