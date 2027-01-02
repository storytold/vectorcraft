//! The composite fonts that placed art brings along.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;
use vectorcraft_doc::text::{COMPOSITE_FONTS_MAX, COMPOSITE_NAME_MAX};
use vectorcraft_doc::{CharClass, CompositeFont, Document, Node, NodeKind};
use vectorcraft_engine_base::{Result, bad};
use vectorcraft_text::FontDb;

/// Every stored family name, including regeneration settings and retained style defaults.
/// Planning reads a private clone so gathering names never changes the destination.
fn family_names(d: &Document) -> Result<BTreeSet<String>> {
    let mut view = d.clone();
    let mut names = BTreeSet::new();
    let mut note = |family: &mut String| {
        names.insert(family.to_lowercase());
    };
    crate::families::each_text_mut(&mut view, &mut |text| {
        for run in &mut text.runs {
            note(&mut run.style.font_family);
        }
        Ok(())
    })?;
    for attrs in view.char_styles.iter_mut().chain(view.para_styles.iter_mut()).flat_map(|style| [&mut style.attrs, &mut style.char_attrs]) {
        if let Some(Value::String(family)) = attrs.get_mut("font_family") {
            note(family);
        }
    }
    let (mut graphs, mut dimensions) = (Vec::new(), Vec::new());
    view.visit_stored(|node, _| {
        // A dimension's options name the family its label is redrawn in.
        if let Some(dimension) = &node.extras().dimension {
            dimensions.push(dimension.options.font_family.clone());
        }
        if node.extras().graph.is_some() {
            graphs.push(node.id);
        }
    });
    for mut family in dimensions {
        note(&mut family);
    }
    for id in graphs {
        if let Some(node) = view.stored_node_mut(id) {
            graph_families(node, &mut note);
        }
    }
    fn brush_graphs(node: &mut Node, note: &mut impl FnMut(&mut String)) {
        graph_families(node, note);
        if let Some(dimension) = node.extras_if_any().and_then(|extras| extras.dimension.as_mut()) {
            note(&mut dimension.options.font_family);
        }
        if let Some(mask) = node.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
            brush_graphs(Arc::make_mut(&mut mask.art), note);
        }
        for child in node.children_mut().into_iter().flatten() {
            brush_graphs(Arc::make_mut(child), note);
        }
    }
    for art in vectorcraft_brush::library(&view).iter_mut().flat_map(|brush| brush.art_mut()) {
        brush_graphs(art, &mut note);
    }
    Ok(names)
}

fn graph_families(node: &mut Node, visit: &mut impl FnMut(&mut String)) {
    if let Some(graph) = node.extras_if_any().and_then(|extras| extras.graph.as_deref_mut()) {
        let labels = &mut graph.label_styles;
        for style in [&mut labels.values, &mut labels.categories, &mut labels.legend].into_iter().flatten() {
            visit(&mut style.font_family);
        }
    }
}

/// Family fields held directly by one node; the adoption walker owns tree/resource traversal.
pub fn node_families(node: &mut Node, visit: &mut impl FnMut(&mut String)) {
    if let NodeKind::Text(text) = &mut node.kind {
        for run in &mut text.runs {
            visit(&mut run.style.font_family);
        }
        // The fonts the file carried for this type are found by the family its runs name.
        for font in text.file_fonts.iter_mut().flat_map(|fonts| fonts.fonts.iter_mut()) {
            visit(&mut font.family);
        }
    }
    // A dimension redraws its label from its own options, so they follow the label's family.
    // A spelling that already names the same font, or one too long for the options, is kept.
    if let Some(dimension) = node.extras_if_any().and_then(|extras| extras.dimension.as_mut()) {
        let family = &mut dimension.options.font_family;
        let mut renamed = family.clone();
        visit(&mut renamed);
        if !CompositeFont::same_name(&renamed, family) && renamed.len() <= ALIAS_BYTES_MAX {
            *family = renamed;
        }
    }
    graph_families(node, visit);
}

/// A fully checked incoming-only rename map and the destination's prospective definitions.
#[derive(Clone, Debug, Default)]
pub struct CompositeImport {
    names: BTreeMap<String, String>,
    pub combined: Vec<CompositeFont>,
}

impl CompositeImport {
    /// Whether no incoming family is looked up.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Leave type in the families that `fonts` define in them.
    pub fn keep(&mut self, fonts: &[CompositeFont]) {
        self.names.retain(|family, _| CompositeFont::named(fonts, family).is_none());
    }

    /// The incoming families (lowercased) that take another name, with that name.
    pub fn renamed(&self) -> impl Iterator<Item = (&str, &str)> {
        self.names.iter().filter(|(from, to)| **from != to.to_lowercase()).map(|(from, to)| (from.as_str(), to.as_str()))
    }

    pub fn rename(&self, family: &mut String) -> bool {
        if let Some(name) = self.names.get(&family.to_lowercase()) {
            let changed = family.as_str() != name.as_str();
            *family = name.clone();
            changed
        } else {
            false
        }
    }
}

/// The longest family name in bytes that a dimension's options keep (`DimensionOptions::validate`).
const ALIAS_BYTES_MAX: usize = 256;

fn composite_alias(base: &str, reserved: &BTreeSet<String>, cmd: &str) -> Result<String> {
    let db = FontDb::global();
    let mut number = 2_u64;
    loop {
        let suffix = format!(" {number}");
        let bytes = ALIAS_BYTES_MAX.saturating_sub(suffix.len());
        let mut stem = String::new();
        for c in base.chars().take(COMPOSITE_NAME_MAX.saturating_sub(suffix.chars().count())) {
            if stem.len() + c.len_utf8() > bytes {
                break;
            }
            stem.push(c);
        }
        let name = format!("{}{suffix}", stem.trim_end());
        if CompositeFont::clean_name(&name).as_deref() == Some(name.as_str())
            && !reserved.contains(&name.to_lowercase())
            && !db.has_installed_family(&name)
        {
            return Ok(name);
        }
        number = number.checked_add(1).ok_or_else(|| bad(cmd, "no free name for a placed composite font"))?;
    }
}

/// Another spelling of `family` that names the same installed font: the font database reads a
/// font's name by its letters and digits alone, while a composite font is named by the exact name
/// (in any case). `None` when no font is installed by the name, or when each spelling tried is
/// another installed font's own name, a composite font of `target` or of the incoming ones
/// (`source_names`), or longer than a dimension's options keep.
fn installed_spelling(family: &str, source_names: &BTreeSet<String>, target: &Document) -> Option<String> {
    let db = FontDb::global();
    if !db.has_installed_family(family) {
        return None;
    }
    let (own, style) = db.canonical(family, "Regular");
    let same_font = |name: &str| {
        let (named, named_style) = db.canonical(name, "Regular");
        named.eq_ignore_ascii_case(&own) && named_style == style
    };
    let free = |name: &str| !source_names.contains(&name.to_lowercase()) && CompositeFont::named(&target.composite_fonts, name).is_none();
    let joined: String = family.split_whitespace().collect();
    let spellings = std::iter::once(joined).chain(["-", "_", "."].map(|mark| format!("{}{mark}", family.trim())));
    spellings.into_iter().find(|name| name.len() <= ALIAS_BYTES_MAX && free(name) && same_font(name))
}

/// The name an incoming use of `family` takes when `target` defines a composite font of that name
/// and the incoming fonts (`source_names`) do not: a spelling that still names the installed font
/// ([`installed_spelling`]), else a name nothing has, not in `reserved`, so type in a missing font
/// stays in one.
fn undefined_alias(family: &str, reserved: &BTreeSet<String>, source_names: &BTreeSet<String>, target: &Document, cmd: &str) -> Result<String> {
    installed_spelling(family, source_names, target).map_or_else(|| composite_alias(family, reserved, cmd), Ok)
}

/// Give `family`, the font of a part of an incoming composite font, its name in `names`, or
/// another one ([`undefined_alias`]) that it joins `names` and `reserved` under, when `target`
/// defines a composite font of that name and the incoming fonts (`source_names`) do not.
fn alias_part(
    family: &mut String,
    names: &mut BTreeMap<String, String>,
    reserved: &mut BTreeSet<String>,
    source_names: &BTreeSet<String>,
    target: &Document,
    cmd: &str,
) -> Result<()> {
    let key = family.to_lowercase();
    if source_names.contains(&key) || CompositeFont::named(&target.composite_fonts, &key).is_none() {
        return Ok(());
    }
    if !names.contains_key(&key) {
        let name = undefined_alias(family, reserved, source_names, target, cmd)?;
        reserved.insert(name.to_lowercase());
        names.insert(key.clone(), name);
    }
    if let Some(name) = names.get(&key) {
        *family = name.clone();
    }
    Ok(())
}

/// Plan used incoming definitions before changing either document or the font database.
/// Keep existing meanings even for an uninstalled family that destination art still names.
pub fn plan_import(
    mut source: Vec<CompositeFont>,
    source_families: BTreeSet<String>,
    dimension_families: BTreeSet<String>,
    target: &Document,
    cmd: &str,
) -> Result<CompositeImport> {
    if source.len() > COMPOSITE_FONTS_MAX || target.composite_fonts.len() > COMPOSITE_FONTS_MAX {
        return Err(bad(cmd, format!("a document keeps at most {COMPOSITE_FONTS_MAX} composite fonts")));
    }
    let mut source_names = BTreeSet::new();
    for font in &source {
        font.check().map_err(|why| bad(cmd, why))?;
        if !source_names.insert(font.name.to_lowercase()) {
            return Err(bad(cmd, format!("two incoming composite fonts are named `{}`", font.name)));
        }
    }
    // A part set in a font that the target defines as a composite font takes another name, as type
    // in that font does: a part can't be set in a composite font.
    let mut names = BTreeMap::new();
    let mut part_reserved = source_families.clone();
    part_reserved.extend(source_names.iter().cloned());
    part_reserved.extend(source.iter().flat_map(|font| font.part_fonts()).map(str::to_lowercase));
    part_reserved.extend(target.composite_fonts.iter().map(|font| font.name.to_lowercase()));
    for font in &mut source {
        for class in CharClass::ALL {
            alias_part(&mut font.parts.get_mut(class).font, &mut names, &mut part_reserved, &source_names, target, cmd)?;
        }
        for set in &mut font.custom {
            alias_part(&mut set.part.font, &mut names, &mut part_reserved, &source_names, target, cmd)?;
        }
    }
    let target_families = family_names(target)?;
    let mut target_taken = target_families.clone();
    for font in target.composite_fonts.iter() {
        target_taken.insert(font.name.to_lowercase());
        target_taken.extend(font.part_fonts().map(str::to_lowercase));
    }
    // Families the source names without defining them as composite fonts, which the target does
    // define: they take a name that is no composite font instead of the target's meaning. An
    // installed font of the name, which the target's composite font hides, is named by another
    // spelling.
    let undefined: Vec<String> = source_families
        .iter()
        .filter(|family| !source_names.contains(*family) && !names.contains_key(*family))
        .filter_map(|family| CompositeFont::named(&target.composite_fonts, family).map(|font| font.name.clone()))
        .collect();
    // Their alias may be a family the target's art already names without defining it, as an
    // earlier placement of the same art left it, so that placement and this one share resources.
    let mut alias_reserved = source_families.clone();
    for font in source.iter().chain(target.composite_fonts.iter()) {
        alias_reserved.insert(font.name.to_lowercase());
        alias_reserved.extend(font.part_fonts().map(str::to_lowercase));
    }
    let mut reserved = source_families;
    reserved.extend(target_families);
    for font in source.iter().chain(target.composite_fonts.iter()) {
        reserved.insert(font.name.to_lowercase());
        reserved.extend(font.part_fonts().map(str::to_lowercase));
    }
    let db = FontDb::global();
    let mut combined = target.composite_fonts.to_vec();
    for font in source {
        let dimension = dimension_families.contains(&font.name.to_lowercase());
        let equal = |other: &&CompositeFont| other.parts == font.parts && other.custom == font.custom;
        // A dimension keeps its own spelling of a reused name of the same font, so only an alias
        // under another name has to fit the bytes its options keep.
        let mut reused = CompositeFont::named(&target.composite_fonts, &font.name).filter(equal);
        let needs_alias = reused.is_none() && (target_taken.contains(&font.name.to_lowercase()) || db.has_installed_family(&font.name));
        if needs_alias {
            // A repeated import reuses its already-installed equal alias.
            reused = target.composite_fonts.iter().find(|other| equal(other) && (!dimension || other.name.len() <= ALIAS_BYTES_MAX));
        }
        let name = match reused {
            Some(other) => other.name.clone(),
            None if needs_alias => composite_alias(&font.name, &reserved, cmd)?,
            None => font.name.clone(),
        };
        reserved.insert(name.to_lowercase());
        names.insert(font.name.to_lowercase(), name.clone());
        if reused.is_none() {
            combined.push(CompositeFont { name, ..font });
        }
    }
    alias_reserved.extend(names.values().map(|name| name.to_lowercase()));
    for family in undefined {
        let name = undefined_alias(&family, &alias_reserved, &source_names, target, cmd)?;
        alias_reserved.insert(name.to_lowercase());
        names.insert(family.to_lowercase(), name);
    }
    // A source document may currently lend fonts to the database. Validate the prospective
    // document, not composite names temporarily registered by a different document.
    if combined.len() > COMPOSITE_FONTS_MAX {
        return Err(bad(cmd, format!("a document keeps at most {COMPOSITE_FONTS_MAX} composite fonts")));
    }
    if let Some(font) = combined.iter().skip(target.composite_fonts.len()).find(|font| db.has_installed_family(&font.name)) {
        return Err(bad(cmd, format!("`{}` is the name of an installed font", font.name)));
    }
    if CompositeFont::usable(&combined).is_some() {
        return Err(bad(cmd, "the composite fonts in the placed art and document cannot stand together"));
    }
    Ok(CompositeImport { names, combined })
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// How many times this thread went through a document's type ([`each_node_with_text_mut`]).
    pub static PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Change text in layers, symbols, graph designs, pattern tiles, saved pattern tiles restored by
/// Cancel, and brush art, including opacity masks in those trees.
pub fn each_text_mut(d: &mut Document, f: &mut impl FnMut(&mut vectorcraft_doc::TextObject) -> Result<()>) -> Result<()> {
    each_node_with_text_mut(d, &mut |n| match &mut n.kind {
        NodeKind::Text(t) => f(t),
        _ => Ok(()),
    })
}

/// Change the nodes [`each_text_mut`] reaches: each type object and each node holding one, and each
/// graph keeping character or paragraph attributes for its labels, with or without labels drawn.
pub fn each_node_with_text_mut(d: &mut Document, f: &mut impl FnMut(&mut Node) -> Result<()>) -> Result<()> {
    fn has_text(n: &Node) -> bool {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(n, &mut std::collections::HashSet::new(), &mut |n| {
            found |= matches!(n.kind, NodeKind::Text(_))
                || n.extras().graph.as_deref().is_some_and(|g| {
                    let l = &g.label_styles;
                    let chars = [&l.values, &l.categories, &l.legend].into_iter().any(Option::is_some);
                    chars || l.values_para.is_some() || l.categories_para.is_some() || l.legend_para.is_some()
                });
        });
        found
    }

    fn visit(n: &mut Node, f: &mut impl FnMut(&mut Node) -> Result<()>) -> Result<()> {
        f(n)?;
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && has_text(&mask.art)
        {
            visit(std::sync::Arc::make_mut(&mut mask.art), f)?;
        }
        for child in n.children_mut().into_iter().flatten() {
            if has_text(child) {
                visit(std::sync::Arc::make_mut(child), f)?;
            }
        }
        Ok(())
    }
    #[cfg(any(test, feature = "test-access"))]
    PASSES.with(|n| n.set(n.get() + 1));
    let trees = d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(d.graph_designs.iter_mut().map(|g| &mut g.art));
    let patterns = d.patterns.iter_mut().chain(d.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()));
    for root in trees.chain(patterns.flat_map(|p| &mut p.art)) {
        if has_text(root) {
            visit(std::sync::Arc::make_mut(root), f)?;
        }
    }
    let mut brushes = vectorcraft_brush::library(d);
    let original_brushes = brushes.clone();
    for art in brushes.iter_mut().flat_map(|b| b.art_mut()) {
        visit(art, f)?;
    }
    if brushes != original_brushes {
        vectorcraft_brush::store(d, &brushes);
    }
    Ok(())
}
