//! Opacity masks with copies of their own of the symbols, patterns and placed files they show. No plate
//! separates a mask, and an image in it masks by its composite colors, so the images of raster effects in
//! it stay in process colors, while visible art that uses the same symbols, patterns and files keeps its
//! spot inks.

use std::collections::{BTreeSet, HashMap};
use std::ops::Bound;
use std::sync::Arc;

use vectorcraft_doc::{Document, ImageBlob, Node};
use vectorcraft_pdf::MaskCopies;

use super::report::KeptPlates;
use super::{Which, definitions_need, needs, needs_shown, scoped_when};
use crate::cmd::fonts::SharedArt;

/// A document whose opacity masks show copies of what they use.
pub(super) struct OwnMaskArt {
    pub doc: Document,
    /// The names of the symbols and patterns and the keys of the placed files copied.
    pub names: BTreeSet<String>,
    /// What each copy is made of, by the copy.
    pub sources: HashMap<SharedArt, SharedArt>,
}

/// `doc` with its opacity masks showing copies of what they use ([`vectorcraft_pdf::with_own_mask_art`]).
/// `None` when no copy has raster effects to make images of, and when those would be the images that the
/// page shows, which keep `plates` of the spot plates of images. Copies keep source IDs for live effects
/// and loss reporting. The private resource names distinguish definitions, and the transparency
/// flattener matches images by ID and key.
pub(super) fn own_definitions(doc: &Document, plates: KeptPlates) -> Option<OwnMaskArt> {
    if plates == KeptPlates::Composite {
        return None;
    }
    let tile = |art: &[Arc<Node>]| art.iter().any(|n| needs(n, Which::All));
    let files = |doc: &Document| doc.placed_files_where(|n| needs(n, Which::All));
    let scoped = scoped_when(definitions_need(doc, Which::All), doc)?;
    let mounted = scoped.with_placed_art();
    let doc = &*mounted;
    if !definitions_need(doc, Which::All) && files(doc).is_empty() {
        return None;
    }
    if plates == KeptPlates::All && !doc.images.values().any(ImageBlob::is_separated) {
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
    let sources = copy_sources(doc, &out, copied);
    Some(OwnMaskArt { doc: out, names, sources })
}

/// What the copies `copied` that `out` holds are made of in `doc`, by the copy, with the symbols,
/// patterns and files that the copies of placed files bring with them.
fn copy_sources(doc: &Document, out: &Document, copied: MaskCopies) -> HashMap<SharedArt, SharedArt> {
    let symbols = copied.symbols.into_iter().map(|(source, copy)| (SharedArt::Symbol(copy), SharedArt::Symbol(source)));
    let patterns = copied.patterns.into_iter().map(|(source, copy)| (SharedArt::Pattern(copy), SharedArt::Pattern(source)));
    let mut sources: HashMap<SharedArt, SharedArt> = symbols.chain(patterns).collect();
    let mut files = copied.placed_files;
    if files.is_empty() {
        return sources;
    }
    let (held, made) = (Names::of(doc), Names::of(out));
    while let Some((source, copy)) = files.pop() {
        let (from, to) = (doc.placed_prefix(&source), out.placed_prefix(&copy));
        sources.insert(SharedArt::File(copy), SharedArt::File(source));
        // Art that a document gave the file names the document's own resources.
        if from.is_empty() || to.is_empty() {
            continue;
        }
        for (original, name) in copies_under(&held.symbols, &made.symbols, &from, &to) {
            if let (Some(original), Some(name)) = (doc.unsliced_copy(&original), out.unsliced_copy(&name)) {
                sources.insert(SharedArt::Symbol(name.to_owned()), SharedArt::Symbol(original.to_owned()));
            }
            sources.insert(SharedArt::Symbol(name), SharedArt::Symbol(original));
        }
        for (original, name) in copies_under(&held.patterns, &made.patterns, &from, &to) {
            sources.insert(SharedArt::Pattern(name), SharedArt::Pattern(original));
        }
        for (original, name) in copies_under(&held.files, &made.files, &from, &to) {
            if sources.insert(SharedArt::File(name.clone()), SharedArt::File(original.clone())).is_none() {
                files.push((original, name));
            }
        }
    }
    sources
}

/// The names of the definitions of a document, and the keys of the placed files it has read.
struct Names {
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    files: BTreeSet<String>,
}

impl Names {
    fn of(doc: &Document) -> Self {
        Self {
            symbols: doc.symbols.iter().map(|symbol| symbol.name.clone()).collect(),
            patterns: doc.patterns.iter().map(|pattern| pattern.name.clone()).collect(),
            files: doc.placed_files_where(|_| true).into_iter().collect(),
        }
    }
}

/// Each name in `held` that starts with `from`, with the name in `made` that has `to` for that start.
fn copies_under(held: &BTreeSet<String>, made: &BTreeSet<String>, from: &str, to: &str) -> Vec<(String, String)> {
    let names = made.range::<str, _>((Bound::Included(to), Bound::Unbounded));
    let ends = names.map_while(|name| Some((name.strip_prefix(to)?, name)));
    ends.map(|(end, name)| (format!("{from}{end}"), name.clone())).filter(|(original, _)| held.contains(original)).collect()
}
