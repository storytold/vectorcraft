//! The document resources of copied characters pasted into type (`text.paste`): the symbols of
//! their inline graphics, the patterns, swatches, text styles, composite fonts and Kinsoku sets
//! they use, added to the document by the rules of `edit.paste` ([`Clipboard::import_into`]).

use std::collections::HashSet;

use craft_geom::Point;
use vectorcraft_doc::{CharStyle, CompositeFont, Document, Node, NodeId, NodeKind, ParaStyle, TextObject, TypeFragment};
use vectorcraft_text::FontDb;

use super::resources::Imported;
use super::{Clipboard, SwatchChoices};
use crate::{DocState, Result};

/// Is a name of `used` in none of `held`?
fn lacks<'a>(used: impl IntoIterator<Item = &'a str>, held: impl IntoIterator<Item = &'a str>) -> bool {
    let held: HashSet<&str> = held.into_iter().collect();
    used.into_iter().any(|name| !held.contains(name))
}

impl Clipboard {
    /// Does pasting the characters a Copy or Cut in the Type tool took ([`Self::type_range`]) into
    /// type of `st` take `text.paste`: they come from another document, or use a resource that was
    /// taken out of their own document, or a swatch that was changed in it, since the copy? The
    /// other characters copied from `st` use the resources it has.
    pub fn type_brings_resources(&self, st: &DocState) -> bool {
        let Some(f) = &self.type_range else { return false };
        self.source_doc != Some(st.uid) || self.type_lacks(f, &st.doc)
    }

    /// Does `d`, the document `f` was copied from, lack a resource `f` uses or give a swatch of it
    /// another color?
    fn type_lacks(&self, f: &TypeFragment, d: &Document) -> bool {
        let swatches = || self.swatches.iter().any(|w| d.swatch(&w.name).is_none_or(|x| x.paint != w.paint || x.spot != w.spot));
        let kinsoku = || f.paras.iter().filter_map(|p| p.kinsoku_set.as_deref()).any(|set| !d.kinsoku_sets.contains(set));
        lacks(self.char_styles.iter().map(|s| s.name.as_str()), d.char_styles.iter().map(|s| s.name.as_str()))
            || lacks(self.para_styles.iter().map(|s| s.name.as_str()), d.para_styles.iter().map(|s| s.name.as_str()))
            || lacks(self.symbols.iter().map(|s| s.name.as_str()), d.symbols.iter().map(|s| s.name.as_str()))
            || lacks(self.patterns.iter().map(|p| p.name.as_str()), d.patterns.iter().map(|p| p.name.as_str()))
            || self.composite_fonts.iter().any(|c| CompositeFont::named(&d.composite_fonts, &c.name).is_none())
            || kinsoku()
            || swatches()
    }

    /// The copied characters `f` as the one object of a clipboard with those of this one's
    /// resources they use, to paste into type where the paragraphs that `joined` is true for take
    /// the attributes of the paragraph they join: their own paragraph style and Kinsoku set are not
    /// used.
    pub(crate) fn for_type(&self, f: &TypeFragment, joined: &[bool]) -> Self {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs = f.runs.clone();
        t.ruby = f.ruby.clone();
        let own = |(p, joined): (&ParaStyle, &bool)| {
            let mut p = p.clone();
            if *joined {
                (p.style_name, p.kinsoku_set) = (None, None);
            }
            p
        };
        if f.paras.len() == joined.len() {
            t.set_paragraph_styles(f.paras.iter().zip(joined).map(own).collect());
        }
        Self { nodes: vec![Node::new(NodeId(1), NodeKind::Text(Box::new(t)))], type_range: None, ..self.clone() }.only_used()
    }

    /// Add the resources of [`Self::for_type`]'s characters to `d` as `edit.paste` adds those of
    /// objects with `choices`, and give back the characters linked to them, at their size in the
    /// document. `same_doc`: `d` is the document they were copied from.
    pub(crate) fn type_into(&self, d: &mut Document, choices: &SwatchChoices, same_doc: bool) -> Result<(TypeFragment, Imported)> {
        let mut imported = self.import_into(d, choices, same_doc)?;
        // Graph labels and inline graphics are measured in the document's composite fonts.
        let _fonts = (!d.composite_fonts.is_empty()).then(|| FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        if !imported.kept_designs.is_empty() {
            crate::cmd::graph::redraw_symbols_with_designs(d, &imported.added_symbols, &imported.kept_designs);
        }
        if !imported.added_designs.is_empty() {
            crate::cmd::graph::refresh_graphs(d, &imported.added_designs, &[], &imported.added_symbols)?;
        }
        let mut f = TypeFragment::default();
        if let Some(n) = self.nodes.first() {
            let mut n = n.clone();
            imported.apply(&mut n, d);
            if let NodeKind::Text(t) = n.kind {
                f.paras = t.paragraph_styles();
                f.runs = t.runs;
                f.ruby = t.ruby;
            }
        }
        d.resolve_runs_inline(&mut f.runs);
        // A paragraph keeps its link to a paragraph style the document has.
        let names: HashSet<&str> = d.para_styles.iter().map(|s| s.name.as_str()).collect();
        for p in &mut f.paras {
            p.style_name.take_if(|name| !names.contains(name.as_str()));
        }
        Ok((f, imported))
    }
}
