//! Placed documents among the objects without transparency: what Convert All Text to Outlines and
//! Convert All Strokes to Outlines find in the files they show, and those files' art put in the
//! document as editable art so that [`super::apply`] can outline it.

use std::collections::{HashMap, HashSet};

use vectorcraft_doc::MAX_INLINE_DEPTH;
use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::symbol_overrides::dynamic_art;

use super::analysis::{OutlineOutput, draws_nothing_at_opacity};
use super::apply::{EFFECT_INCOMPLETE, paints_stroke, stroked};
use super::options::FlattenOptions;
use super::{Document, EngineError, Node, NodeId, NodeKind, PlacedDocument, Rect, Result, effects};
use crate::gradient_inks::{InkNotes, in_one_set, noting_stroke_inks};
use crate::placed::{box_nodes, expand_read};
use crate::symbols::{MAX_EXPAND_NODES, expand_drawn_instance, expands_as_drawn};

pub const C: &str = "object.flattenTransparency";

/// What the visible art of a placed document or a symbol holds, the symbols and placed documents
/// in it included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    /// Type that the type option outlines.
    pub text: bool,
    /// Type anywhere in the art: what flattening the art itself outlines.
    pub any_text: bool,
    /// Stroked shapes that only groups and layers hold, which the stroke option outlines.
    pub strokes: bool,
    /// Stroked shapes anywhere in the art, those in live objects included: what flattening the art
    /// itself outlines.
    pub any_strokes: bool,
    /// How many placed documents stay with art that can hold type or strokes: those whose file, or
    /// a file placed in it, can't be read or changed since it was read, and those in the instances
    /// [`Files::instance`] leaves.
    pub unread: usize,
    /// Strokes of type, those of its inline graphics included.
    pub text_strokes: bool,
    /// Type and strokes, as [`Self::text`] and [`Self::strokes`] count them, in the instances
    /// [`Files::instance`] leaves: the outline options do not reach them.
    pub live_text: bool,
    pub live_strokes: bool,
    /// Such an instance holds type, and strokes of type or strokes in live objects: the two outline
    /// options together also turn the strokes of type, and those of live objects with type, into
    /// fills.
    pub live_strokes_with_text: bool,
}

/// What the symbols of one document hold, by name and by how many inline graphics they are shown
/// inside ([`Files::inline`]). An instance that changes strokes of its symbol has an entry of its
/// own, with its id.
type Symbols = HashMap<(String, Option<NodeId>, u32), Holds>;

/// The placed documents one flattening looks at and replaces by their art.
pub struct Files {
    /// What each file read holds, by its key, its path (one copy of a file can be missing where
    /// another is there) and by how many files and inline graphics it was looked at inside: at
    /// [`MAX_DEPTH`], the files in it are not looked at, and at [`MAX_INLINE_DEPTH`], the inline
    /// graphics in it are not.
    placed: HashMap<(String, String, usize, u32), Holds>,
    /// What each of the document's symbols that a file's art shows holds, by how many files that art
    /// is in.
    symbols: HashMap<usize, Symbols>,
    /// How many files are being looked at inside one another.
    depth: usize,
    /// How many inline graphics are being looked at inside one another, those of the files around
    /// included: at [`MAX_INLINE_DEPTH`], those in them do not draw and are not looked at.
    pub inline: u32,
    /// The placed documents replaced by their art, each with the keys of the files it was in and
    /// its own.
    pub opened: HashMap<NodeId, Vec<String>>,
    /// Placed documents and symbol instances that could not be replaced.
    stay: HashSet<NodeId>,
    /// How many more objects the files' art may make.
    pub left: u64,
    /// What was done to art of the opened files that nested too deep, each once.
    nested: Vec<String>,
    /// A file's art nested too deep, even if its placed document's frame does not show on the pages.
    pub(super) nested_anywhere: bool,
    /// When pages are set, `nested` reports only files whose placed document's frame shows on those pages, and
    /// `inks` only strokes that show on them. With `None`, both report files regardless of where they show.
    pub(super) pages: Option<Vec<Rect>>,
    /// What outlining strokes in the files' art changed about their inks, for those that show on the pages.
    pub(super) inks: InkNotes,
    /// Outlining a stroke in the files' art that shows on none of the pages changed its inks.
    pub(super) inks_elsewhere: bool,
}

/// The objects in the opacity masks of `art`, each with the object of `art` that has the mask. A mask on art
/// of another mask counts for the object that has the outer one.
fn mask_owners(art: &Node) -> HashMap<NodeId, NodeId> {
    let mut owners = HashMap::new();
    art.walk(&mut |n| {
        if let Some(mask) = &n.extras().mask {
            vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |c| {
                owners.insert(c.id, n.id);
            });
        }
    });
    owners
}

impl Default for Files {
    fn default() -> Self {
        Self::new()
    }
}

impl Files {
    /// [`Self::new`] with `left` objects that the files' art may make.
    #[cfg(feature = "test-access")]
    pub fn with_left(left: u64) -> Self {
        Self { left, ..Self::new() }
    }

    pub fn new() -> Self {
        Self {
            placed: HashMap::new(),
            symbols: HashMap::new(),
            depth: 0,
            inline: 0,
            opened: HashMap::new(),
            stay: HashSet::new(),
            left: MAX_EXPAND_NODES as u64,
            nested: vec![],
            nested_anywhere: false,
            pages: None,
            inks: InkNotes::default(),
            inks_elsewhere: false,
        }
    }

    /// What was done to art of the opened files that nested too deep, each once.
    pub(super) fn into_nested(self) -> Vec<String> {
        self.nested
    }

    /// Adds `notes` about the file's art. When pages are set, its placed document's frame must show on one of them.
    fn note_nested(&mut self, d: &mut Document, id: NodeId, placed: Option<Node>, notes: Vec<String>) -> Result<()> {
        self.nested_anywhere |= !notes.is_empty();
        if !notes.iter().any(|note| !self.nested.contains(note)) {
            return Ok(());
        }
        if let Some((pages, placed)) = self.pages.as_deref().zip(placed) {
            let opened = std::mem::replace(d.node_mut(id).ok_or(EngineError::NoNode(id))?, placed);
            let shows = d.is_visible(id) && d.node(id).is_some_and(|n| !OutlineOutput::new(pages, d, id).misses_with_masks(d, n));
            *d.node_mut(id).ok_or(EngineError::NoNode(id))? = opened;
            if !shows {
                return Ok(());
            }
        }
        for note in notes {
            if !self.nested.contains(&note) {
                self.nested.push(note);
            }
        }
        Ok(())
    }

    /// Adds what outlining `strokes`, those of objects in the art `id` of a file, changed about their inks. When
    /// pages are set, the stroke must show on one of them.
    fn note_inks(&mut self, d: &Document, id: NodeId, strokes: Vec<(NodeId, InkNotes)>) {
        let mut masked = None;
        for (stroke, inks) in strokes {
            let all = self.inks.and(inks);
            if all == self.inks {
                continue;
            }
            let shows = self.pages.as_deref().is_none_or(|pages| {
                // Art of an opacity mask shows where the object with the mask does.
                let shown = if d.node(stroke).is_some() {
                    stroke
                } else {
                    let owners = masked.get_or_insert_with(|| d.node(id).map(mask_owners).unwrap_or_default());
                    owners.get(&stroke).copied().unwrap_or(id)
                };
                d.is_visible(shown) && d.node(shown).is_some_and(|n| !OutlineOutput::new(pages, d, shown).misses_with_masks(d, n))
            });
            if shows {
                self.inks = all;
            } else {
                self.inks_elsewhere = true;
            }
        }
    }

    /// Whether `id` is art of a file that took the place of its placed document.
    pub fn is_opened(&self, id: NodeId) -> bool {
        self.opened.contains_key(&id)
    }

    /// How many placed documents were replaced.
    pub fn opened(&self) -> usize {
        self.opened.len()
    }

    /// Whether placed document `id` showing the file `key`, in the art of the opened `file`, can be
    /// replaced: not when that art is in the same file, or in [`MAX_DEPTH`] files.
    pub fn opens(&self, file: Option<NodeId>, id: NodeId, key: &str) -> bool {
        let within = self.within(file);
        !self.stay.contains(&id) && within.len() < MAX_DEPTH && !within.iter().any(|k| k == key)
    }

    /// The keys of the files that the art of the opened `file` is in.
    fn within(&self, file: Option<NodeId>) -> &[String] {
        file.and_then(|f| self.opened.get(&f)).map_or(&[], Vec::as_slice)
    }

    /// Whether placed document or symbol instance `id` could not be replaced.
    pub fn stays(&self, id: NodeId) -> bool {
        self.stay.contains(&id)
    }

    /// What the file `p` of `d` shows holds: nothing when `p` or the file's art has no width or no
    /// height, which draws nothing.
    pub fn placed(&mut self, d: &Document, p: &PlacedDocument) -> Holds {
        if self.depth >= MAX_DEPTH || p.art_xf(p.natural()).is_none() {
            return Holds::default();
        }
        let at = (p.key.clone(), p.link.path.clone(), self.depth, self.inline);
        if let Some(h) = self.placed.get(&at) {
            return *h;
        }
        let mut h = Holds::default();
        match d.read_placed_file(p) {
            Some(read) if p.art_xf(read.frame).is_none() => {}
            Some(read) => {
                self.depth += 1;
                self.art(&read.doc, &read.art, (true, false), &mut HashMap::new(), &mut h);
                self.depth -= 1;
                // While `p` stays, it is one placed document, whatever its file places.
                h.unread = h.unread.min(1);
            }
            None => h.unread = 1,
        }
        self.placed.insert(at, h);
        h
    }

    /// What the file `p` of `d` shows holds, `p` being in the art of the opened `file` if any: the
    /// files around it count toward [`MAX_DEPTH`].
    pub fn placed_within(&mut self, d: &Document, p: &PlacedDocument, file: Option<NodeId>) -> Holds {
        self.depth = self.within(file).len();
        let h = self.placed(d, p);
        self.depth = 0;
        h
    }

    /// What the art that instance `n` of symbol `name` of `d`, in the art of the opened `file`, shows
    /// holds.
    pub fn instance(&mut self, d: &Document, n: &Node, name: &str, file: Option<NodeId>) -> Holds {
        let depth = self.within(file).len();
        self.depth = depth;
        let mut known = self.symbols.remove(&depth).unwrap_or_default();
        let h = self.instance_in(d, n, name, &mut known);
        self.symbols.insert(depth, known);
        self.depth = 0;
        h
    }

    /// The art drawn for an instance in perspective or with effects on its fills and strokes names
    /// the resources of the files placed in it as the canvas mounts them, which the document does not
    /// hold. Such an instance stays as it is.
    fn instance_in(&mut self, d: &Document, n: &Node, name: &str, known: &mut Symbols) -> Holds {
        let h = self.symbol_in(d, n, name, known);
        if h != Holds::default() && expands_as_drawn(n) && places_files(d, n) {
            // The type and strokes can also be the symbol's own: then the warning still says that
            // art stays.
            let unread = self.files_with_art(d, n, false, &mut HashMap::new()).max(1);
            return Holds {
                any_text: h.any_text,
                any_strokes: h.any_strokes,
                unread,
                live_text: h.text || h.live_text,
                live_strokes: h.strokes || h.live_strokes,
                live_strokes_with_text: h.text && (h.any_strokes || h.text_strokes) || h.live_strokes_with_text,
                ..Holds::default()
            };
        }
        h
    }

    /// What the art of symbol `name` holds as instance `n` shows it, with the strokes that the
    /// instance adds to it or takes from it.
    fn symbol_in(&mut self, d: &Document, n: &Node, name: &str, known: &mut Symbols) -> Holds {
        let restroked = n.extras().symbol_overrides.iter().any(|o| o.stroke.is_some());
        let key = (name.to_owned(), restroked.then_some(n.id), self.inline);
        if let Some(h) = known.get(&key) {
            return *h;
        }
        known.insert(key.clone(), Holds::default());
        let mut h = Holds::default();
        if let Some(s) = d.symbols.iter().find(|s| s.name == name) {
            // An instance draws its symbol's art also when that art is marked hidden.
            if restroked {
                self.shown_art(d, &dynamic_art(&s.art, n), (true, false), known, &mut h);
            } else {
                self.shown_art(d, &s.art, (true, false), known, &mut h);
            }
        }
        known.insert(key, h);
        h
    }

    /// How many placed documents whose files hold type or strokes, or can't be read, are in `n`, art
    /// of `d`, with those in its symbols, its opacity masks and the inline graphics of its type.
    /// Hidden ones count, as they do outside symbols, and those in a clipping path (`clipping`: `n`
    /// is in one) do not. `known`: how many are in the symbols of `d`, by name and by how many inline
    /// graphics they are shown inside.
    pub fn files_with_art(&mut self, d: &Document, n: &Node, clipping: bool, known: &mut HashMap<(String, u32), usize>) -> usize {
        let clipping = clipping || n.is_clipping_path();
        let mut count = match &n.kind {
            NodeKind::PlacedDocument(p) if !clipping => usize::from(self.placed(d, p) != Holds::default()),
            NodeKind::SymbolInstance { symbol, .. } if !clipping => self.files_in_symbol(d, symbol, known),
            NodeKind::Text(t) if !clipping && self.inline < MAX_INLINE_DEPTH => {
                self.inline += 1;
                let inline = t.runs.iter().filter_map(|r| r.inline.as_ref());
                let count = inline.fold(0, |sum: usize, i| sum.saturating_add(self.files_in_symbol(d, &i.symbol, known)));
                self.inline -= 1;
                count
            }
            _ => 0,
        };
        if let Some(mask) = n.extras().mask.as_deref() {
            count = count.saturating_add(self.files_with_art(d, &mask.art, false, known));
        }
        let clip_at = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            count = count.saturating_add(self.files_with_art(d, c, clipping || clip_at == Some(i), known));
        }
        count
    }

    fn files_in_symbol(&mut self, d: &Document, name: &str, known: &mut HashMap<(String, u32), usize>) -> usize {
        let key = (name.to_owned(), self.inline);
        if let Some(count) = known.get(&key) {
            return *count;
        }
        known.insert(key.clone(), 0);
        let count = d.symbols.iter().find(|s| s.name == name).map_or(0, |s| self.files_with_art(d, &s.art, false, known));
        known.insert(key, count);
        count
    }

    /// Add what `n`, art with the resources of `d`, holds to `h`. `at`: whether only groups and
    /// layers hold it, and whether it is in a clipping path. `symbols`: what the symbols of `d` hold.
    pub fn art(&mut self, d: &Document, n: &Node, at: (bool, bool), symbols: &mut Symbols, h: &mut Holds) {
        if n.visible {
            self.shown_art(d, n, at, symbols, h);
        }
    }

    fn shown_art(&mut self, d: &Document, n: &Node, (leaf, clipping): (bool, bool), symbols: &mut Symbols, h: &mut Holds) {
        let clipping = clipping || n.is_clipping_path();
        let inner = match &n.kind {
            NodeKind::Text(t) => {
                (h.text, h.any_text) = (true, true);
                let frame = t.type_path_appearance().is_some_and(paints_stroke);
                h.text_strokes |= frame || paints_stroke(&n.appearance) || t.runs.iter().any(|r| r.style.has_stroke());
                if self.inline < MAX_INLINE_DEPTH {
                    self.inline += 1;
                    for inline in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                        let graphic = self.symbol_in(d, n, &inline.symbol, symbols);
                        h.text_strokes |= graphic.any_strokes || graphic.text_strokes || graphic.live_strokes_with_text;
                    }
                    self.inline -= 1;
                }
                return;
            }
            NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. } => {
                h.any_strokes |= stroked(n);
                h.strokes |= leaf && stroked(n);
                return;
            }
            // In a clipping path, these stay as they are.
            NodeKind::SymbolInstance { symbol, .. } if !clipping => self.instance_in(d, n, symbol, symbols),
            NodeKind::PlacedDocument(p) if !clipping => self.placed(d, p),
            _ => Holds::default(),
        };
        h.text |= inner.text;
        h.any_text |= inner.any_text;
        h.any_strokes |= inner.any_strokes;
        h.strokes |= leaf && inner.strokes;
        h.live_text |= inner.live_text;
        h.live_strokes |= leaf && inner.live_strokes;
        h.text_strokes |= inner.text_strokes;
        h.live_strokes_with_text |= inner.live_strokes_with_text;
        h.unread = h.unread.saturating_add(inner.unread);
        let leaf = leaf && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        let clip_at = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            self.art(d, c, (leaf, clipping || clip_at == Some(i)), symbols, h);
        }
    }

    /// Replace placed document `id` of `d`, in the art of the opened `file` if any, by its art. One
    /// that stays takes nothing off the limit.
    pub fn open(&mut self, d: &mut Document, id: NodeId, file: Option<NodeId>) -> Result<()> {
        vectorcraft_doc::cancel::check()?;
        let Some(n) = d.node(id) else { return Ok(()) };
        let NodeKind::PlacedDocument(p) = &n.kind else { return Ok(()) };
        let p = p.clone();
        let Some(read) = d.read_placed_file(&p) else {
            self.stay.insert(id);
            return Ok(());
        };
        let boxed = is_measured(d, id);
        // The box that the art gets counts too.
        let made = read.art.count_with_masks() as u64 + if boxed { box_nodes(&p, &read) } else { 0 };
        let left = self.left.checked_sub(made).ok_or_else(too_many)?;
        // The art left out draws no more once the file is opened.
        let placed = self.pages.is_some().then(|| n.clone());
        let planned = (n.count_with_masks() as u64).saturating_sub(1) + made;
        let mut notes = vec![];
        // Nothing flattens the outlines that this makes of strokes.
        let (expanded, strokes) = noting_stroke_inks(|| in_one_set(|| expand_read(d, id, &read, boxed, &mut notes, C)));
        if expanded? {
            // Paths whose effects can't follow the placement are the art of the effects now.
            let more = d.node(id).map_or(0, |n| (n.count_with_masks() as u64).saturating_sub(planned));
            let left = left.checked_sub(more).ok_or_else(too_many)?;
            self.note_nested(d, id, placed, notes)?;
            self.note_inks(d, id, strokes);
            self.left = left;
            let mut within = file.and_then(|f| self.opened.get(&f)).cloned().unwrap_or_default();
            within.push(p.key);
            self.opened.insert(id, within);
        } else {
            self.stay.insert(id);
        }
        Ok(())
    }

    /// Replace symbol instance `id` of `d`, in a file's art, by the art it draws. One that stays
    /// takes nothing off the limit. The art drawn for an instance that shows is an error when a geometry
    /// effect in it could not be applied in full, which only counts with
    /// [`FlattenOptions::whole_effects`]; an instance that does not show then stays.
    pub fn open_symbol(&mut self, d: &mut Document, id: NodeId, o: &FlattenOptions) -> Result<()> {
        vectorcraft_doc::cancel::check()?;
        let (mut left, mut incomplete) = (self.left, false);
        let expanded = expand_drawn_instance(d, id, &mut left, o.whole_effects.then_some(&mut incomplete))?;
        // The fill or stroke of a group around it paints no shape of an instance.
        if incomplete && d.is_visible(id) && !draws_nothing_at_opacity(d, id) {
            return Err(EngineError::Other(EFFECT_INCOMPLETE.into()));
        }
        if expanded.ok_or_else(too_many)? {
            self.left = left;
        } else {
            self.stay.insert(id);
        }
        Ok(())
    }
}

/// Whether `art` of `d`, or a symbol in it, holds a placed document, in its opacity masks and the
/// inline graphics of its type too. Without recursion through the symbols: nothing limits how many
/// inline graphics a document has inside one another.
pub fn places_files(d: &Document, art: &Node) -> bool {
    let (mut seen, mut names, mut next) = (HashSet::new(), vec![], Some(art));
    while let Some(art) = next {
        let (mut found, mut used) = (false, vec![]);
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| match &n.kind {
            NodeKind::PlacedDocument(_) => found = true,
            NodeKind::SymbolInstance { symbol, .. } => used.push(symbol.as_str()),
            NodeKind::Text(t) => used.extend(t.runs.iter().filter_map(|r| Some(r.inline.as_ref()?.symbol.as_str()))),
            _ => {}
        });
        if found {
            return true;
        }
        // The first symbol used is looked into first, with all it uses.
        names.extend(used.into_iter().rev());
        let mut unseen = std::iter::from_fn(|| names.pop()).filter(|name| seen.insert(*name));
        next = unseen.find_map(|name| d.symbols.iter().find(|s| s.name == name)).map(|s| &*s.art);
    }
    false
}

/// Whether the box of object `id` of `d` is measured, and no object on the way would draw an
/// unpainted path of that box: `id` is in an envelope, which maps its content by the box around it,
/// or area type wraps around it or a group that holds it, and it is held only by envelopes and by
/// groups and layers without effects or paint of their own that are not compound shapes. A Pathfinder
/// effect counts only on a layer or a group that does not clip: on the others it combines nothing.
fn is_measured(d: &Document, id: NodeId) -> bool {
    let changed = |n: &Node| {
        let combines = matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. });
        n.appearance.effects.iter().any(|e| e.visible && (combines || !effects::is_pathfinder(&e.id)))
    };
    let plain = |n: &Node| !n.is_compound_shape() && !changed(n) && !n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none());
    let Some(path) = d.ancestry(id) else { return false };
    let mut measured = false;
    for n in path.into_iter().filter_map(|holder| d.node(holder)) {
        measured |= n.extras().wrap.is_some() && !n.is_layer();
        if n.id == id {
            return measured && !changed(n);
        }
        match n.kind {
            NodeKind::Envelope { .. } => measured = true,
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {}
            _ => return false,
        }
        if !plain(n) {
            return false;
        }
    }
    false
}

fn too_many() -> EngineError {
    EngineError::Other("Flatten Transparency: outlining the type and strokes of placed files makes too many objects".into())
}

/// The warning for `count` placed documents with art that stays as it is ([`Holds::unread`]).
pub fn unread_warning(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some(
            "1 placed document can still hold type or strokes: its file, or a file placed in it, can't be found, or changed since it was read (relink or update it), or is in a symbol that draws in perspective or with effects on its fills or strokes"
                .into(),
        ),
        n => Some(format!(
            "{n} placed documents can still hold type or strokes: their files, or files placed in them, can't be found, or changed since they were read (relink or update them), or are in symbols that draw in perspective or with effects on their fills or strokes"
        )),
    }
}

/// The warning an output gives when the outline options left type (`text`) or strokes as they are
/// in symbol instances of placed documents ([`Holds::live_text`], [`Holds::live_strokes`]). It says
/// what may stay: a writer that applies the instance's perspective or effects outlines some of it.
pub fn live_instance_warning(text: bool, strokes: bool) -> Option<String> {
    let what = match (text, strokes) {
        (false, false) => return None,
        (true, false) => "type",
        (false, true) => "strokes",
        (true, true) => "type and strokes",
    };
    Some(format!(
        "{what} may not be converted to outlines in a placed document's symbol instance that is in perspective or has effects on its fills or strokes: its symbol or opacity mask holds another placed document"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unread_warning_counts_placed_documents() {
        assert_eq!(unread_warning(0), None);
        assert!(unread_warning(1).unwrap().starts_with("1 placed document can"));
        assert!(unread_warning(3).unwrap().starts_with("3 placed documents can"));
    }

    #[test]
    fn the_live_instance_warning_names_what_stays() {
        assert_eq!(live_instance_warning(false, false), None);
        for (text, strokes, what) in [(true, false, "type"), (false, true, "strokes"), (true, true, "type and strokes")] {
            assert!(live_instance_warning(text, strokes).unwrap().starts_with(&format!("{what} may not be converted to outlines")), "{what}");
        }
    }
}
