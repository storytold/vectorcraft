//! Print separations: opacity masks with copies of their own of the symbols, patterns and placed files
//! they show. No plate separates a mask, so the images of raster effects in it stay in process colors,
//! while visible art that uses the same symbols, patterns and files keeps its spot inks on their plates.

use std::collections::BTreeSet;
use std::sync::Arc;

use vectorcraft_doc::{Document, Node};

use super::{Which, definitions_need, needs, needs_shown};

/// `doc` with its opacity masks showing copies of what they use ([`vectorcraft_pdf::with_own_mask_art`]),
/// and the names of the symbols and patterns and the keys of the placed files copied. `None` when no
/// copy has raster effects to make images of. Copies keep source IDs for live effects and loss
/// reporting. The private resource names distinguish definitions, and the transparency flattener
/// matches images by ID and key.
pub(super) fn own_definitions(doc: &Document) -> Option<(Document, BTreeSet<String>)> {
    let tile = |art: &[Arc<Node>]| art.iter().any(|n| needs(n, Which::All));
    let files = |doc: &Document| doc.placed_files_where(|n| needs(n, Which::All));
    if !definitions_need(doc, Which::All) && !doc.mounts_placed(vectorcraft_brush::brush_dependencies) {
        return None;
    }
    let scoped = vectorcraft_brush::with_placed_brushes(doc);
    let mounted = scoped.with_placed_art();
    let doc = &*mounted;
    if !definitions_need(doc, Which::All) && files(doc).is_empty() {
        return None;
    }
    let out = vectorcraft_pdf::with_own_mask_art(doc)?;
    let known: BTreeSet<&str> = doc.symbols.iter().map(|s| s.name.as_str()).chain(doc.patterns.iter().map(|p| p.name.as_str())).collect();
    let symbols = out.symbols.iter().map(|s| (&s.name, needs_shown(&s.art, Which::All)));
    let patterns = out.patterns.iter().map(|p| (&p.name, tile(&p.art)));
    let copies: Vec<(&String, bool)> = symbols.chain(patterns).filter(|(name, _)| !known.contains(name.as_str())).collect();
    let imaged = copies.iter().any(|(_, imaged)| *imaged) || files(&out).iter().any(|key| !doc.prepared_placement(key));
    let mut names: BTreeSet<String> = copies.into_iter().map(|(name, _)| name.clone()).collect();
    names.extend(out.placed_files_where(|_| true).into_iter().filter(|key| !doc.prepared_placement(key)));
    imaged.then_some((out, names))
}
