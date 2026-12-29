//! Print separations: opacity masks with copies of their own of the symbols, patterns and placed files
//! they show. No plate separates a mask, so the images of raster effects in it stay in process colors,
//! while visible art that uses the same symbols, patterns and files keeps its spot inks on their plates.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use vectorcraft_doc::{Document, Node};

use super::{Which, needs, needs_shown};

/// What [`own_definitions`] makes of a document.
pub(super) struct OwnMaskArt {
    pub doc: Document,
    /// The names of the symbols and patterns and the keys of the placed files that only masks show.
    pub names: BTreeSet<String>,
    /// The key of the placed file that each copied file is made of, by the key of the copy.
    pub files: HashMap<String, String>,
}

/// `doc` with its opacity masks showing copies of what they use ([`vectorcraft_pdf::with_own_mask_art`]).
/// `None` when no copy has raster effects to make images of. Copies keep source IDs for live effects
/// and loss reporting. The private resource names distinguish definitions, and the transparency
/// flattener matches images by ID and key.
pub(super) fn own_definitions(doc: &Document) -> Option<OwnMaskArt> {
    let tile = |art: &[Arc<Node>]| art.iter().any(|n| needs(n, Which::All));
    let files = |doc: &Document| doc.placed_files_where(|n| needs(n, Which::All));
    let scoped = vectorcraft_brush::with_placed_brushes(doc);
    let mounted = scoped.with_placed_art();
    let doc = &*mounted;
    if !doc.symbols.iter().any(|s| needs_shown(&s.art, Which::All)) && !doc.patterns.iter().any(|p| tile(&p.art)) && files(doc).is_empty() {
        return None;
    }
    let (out, copied) = vectorcraft_pdf::with_own_mask_art(doc)?;
    let known: BTreeSet<&str> = doc.symbols.iter().map(|s| s.name.as_str()).chain(doc.patterns.iter().map(|p| p.name.as_str())).collect();
    let symbols = out.symbols.iter().map(|s| (&s.name, needs_shown(&s.art, Which::All)));
    let patterns = out.patterns.iter().map(|p| (&p.name, tile(&p.art)));
    let copies: Vec<(&String, bool)> = symbols.chain(patterns).filter(|(name, _)| !known.contains(name.as_str())).collect();
    let imaged = copies.iter().any(|(_, imaged)| *imaged) || files(&out).iter().any(|key| !doc.prepared_placement(key));
    if !imaged {
        return None;
    }
    let mut names: BTreeSet<String> = copies.into_iter().map(|(name, _)| name.clone()).collect();
    names.extend(out.placed_files_where(|_| true).into_iter().filter(|key| !doc.prepared_placement(key)));
    let files = file_sources(doc, &out, copied.placed_files);
    Some(OwnMaskArt { doc: out, names, files })
}

/// The key in `doc` of what each placed file of `out` is a copy of, by the key of the copy: those of
/// `copied`, given as source and copy, and the files placed in them.
fn file_sources(doc: &Document, out: &Document, copied: Vec<(String, String)>) -> HashMap<String, String> {
    let (held, made) = (doc.placed_files_where(|_| true), out.placed_files_where(|_| true));
    let mut sources = HashMap::new();
    let mut left = copied;
    while let Some((source, copy)) = left.pop() {
        let (from, to) = (doc.placed_prefix(&source), out.placed_prefix(&copy));
        if sources.insert(copy, source).is_some() || from.is_empty() || to.is_empty() {
            continue;
        }
        let inner = made.iter().filter_map(|key| Some((format!("{from}{}", key.strip_prefix(&to)?), key.clone())));
        left.extend(inner.filter(|(original, name)| held.contains(original) && !sources.contains_key(name)));
    }
    sources
}
