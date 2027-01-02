//! The fonts an EPS carries (embeds) for type whose fonts aren't available here, kept with the
//! document as PDF import keeps a PDF's (#4568): the glyphs its type is shown in, gathered as the
//! program runs, become one font per family and style ([`vectorcraft_text::build_file_font`]),
//! which draws that type as the file draws it until its text is edited
//! ([`vectorcraft_doc::FileFonts`]).
//!
//! Each glyph comes from the font program the file carries (a Type 1 font's charstrings, a Type 42
//! font's TrueType glyph): its outline and advance, for the character its code shows. The first
//! glyph of each character is kept; a string that uses a different glyph for a character is drawn
//! as outlines instead.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::{CharStyle, Document, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, Node, NodeKind, TextObject};
use vectorcraft_text::embed::stricter_fs_type;
use vectorcraft_text::{
    FileFontInfo, FileGlyph, FontDb, FontFace, GlyphNeeds, MAX_FILE_GLYPHS, build_file_font, can_write_file_advance, can_write_file_glyph,
    composing_characters,
};

/// The most glyphs gathered from one file, in all its fonts (an outline is some hundreds of bytes).
const MAX_GLYPHS: usize = 200_000;

/// The glyphs gathered so far.
#[derive(Default)]
pub(crate) struct FileFontGlyphs {
    fonts: Vec<Gathered>,
    /// Each font (family and style) by its index in `fonts`.
    index: HashMap<(String, String), usize>,
    /// Glyphs gathered, in all.
    count: usize,
}

/// The glyphs of one family and style.
struct Gathered {
    family: String,
    style: String,
    info: FileFontInfo,
    glyphs: Vec<FileGlyph>,
    /// Each character's glyph, by its index in `glyphs`.
    chars: HashMap<char, usize>,
    /// Characters that type in it shows in the fallback font ([`FileFontGlyphs::leave_out`]).
    left_out: HashSet<char>,
    /// The letters and marks that `left_out` is made of.
    left_out_parts: HashSet<char>,
    /// The composed letters with a glyph, by each letter and mark that composes them.
    composed_of: HashMap<char, Vec<char>>,
    /// Whether the font built from it has glyphs of a program: one that can't be written stays in `glyphs`, for
    /// [`FileFontGlyphs::fits`], and isn't in the font.
    writes: bool,
}

#[cfg(test)]
thread_local! {
    /// How many glyphs [`FileFontGlyphs::fits`] has compared with another glyph on this thread.
    static COMPARED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl Gathered {
    /// Would a glyph for `ch` be drawn in place of a letter and its marks that show in the fallback font? The shaper
    /// composes them where the font has the composed letter.
    fn composes_left_out(&self, ch: char) -> bool {
        !self.left_out.is_empty() && self.composes_with(ch, &HashSet::new(), &HashSet::new())
    }

    /// [`Self::composes_left_out`] once `chars`, made of the letters and marks `parts`, are left out too.
    fn composes_with(&self, ch: char, chars: &HashSet<char>, parts: &HashSet<char>) -> bool {
        let made_of = composing_characters(ch);
        made_of.iter().skip(1).any(|c| self.left_out.contains(c) || chars.contains(c))
            && made_of.iter().all(|c| self.left_out_parts.contains(c) || parts.contains(c))
    }
}

impl FileFontGlyphs {
    /// The font of `family` and `style` (made with `info` the first time): its index. Before it
    /// takes the glyphs of a font program, [`Self::restrict`] applies that program's license.
    pub fn font(&mut self, family: &str, style: &str, info: impl FnOnce() -> FileFontInfo) -> usize {
        if let Some(&i) = self.index.get(&(family.to_string(), style.to_string())) {
            return i;
        }
        let i = self.fonts.len();
        self.fonts.push(Gathered {
            family: family.to_string(),
            style: style.to_string(),
            info: info(),
            glyphs: vec![],
            chars: HashMap::new(),
            left_out: HashSet::new(),
            left_out_parts: HashSet::new(),
            composed_of: HashMap::new(),
            writes: false,
        });
        self.index.insert((family.to_string(), style.to_string()), i);
        i
    }

    /// Font `font` also draws `glyphs` of a font program with license flags `fs_type` (OS/2 `fsType`):
    /// it takes the stricter of those and its own, so that no glyph of a restricted program is
    /// kept under another program's permissive flags. A font without glyphs that can be written takes
    /// `fs_type`: it draws no type of the program it was made for. When none of `glyphs` can be written
    /// ([`can_write_file_glyph`]), the font has nothing of the program and keeps its flags.
    pub fn restrict(&mut self, font: usize, fs_type: Option<u16>, glyphs: &[FileGlyph]) {
        if let Some(f) = self.fonts.get_mut(font)
            && glyphs.iter().any(|g| can_write_file_glyph(&g.outline))
        {
            f.info.fs_type = if f.writes { stricter_fs_type(f.info.fs_type, fs_type) } else { fs_type };
            f.writes = true;
        }
    }

    /// Can `glyphs` all be drawn in font `font`: no character among them has a glyph there, or
    /// earlier in `glyphs`, that differs in outline or advance (a font keeps one glyph per
    /// character), and the font has room for the characters it doesn't have yet and can be written
    /// with their outlines and advances ([`can_write_file_glyph`], [`can_write_file_advance`])? Each
    /// glyph is compared with the one its character has, once, as PDF import does. A character left
    /// out of the font ([`Self::leave_out`]) can't be drawn in it, nor one composed of a letter and marks left out.
    pub fn fits(&self, font: usize, glyphs: &[FileGlyph]) -> bool {
        let Some(f) = self.fonts.get(font) else { return false };
        if glyphs.iter().any(|g| f.left_out.contains(&g.ch)) {
            return false;
        }
        let mut new: HashMap<char, &FileGlyph> = HashMap::new();
        for g in glyphs {
            let kept = f.chars.get(&g.ch).and_then(|&k| f.glyphs.get(k)).or_else(|| new.get(&g.ch).copied());
            #[cfg(test)]
            if kept.is_some() {
                COMPARED.set(COMPARED.get() + 1);
            }
            match kept {
                Some(k) if k.outline != g.outline || k.advance != g.advance => return false,
                Some(_) => {}
                None if !can_write_file_glyph(&g.outline) || !can_write_file_advance(g.advance) => return false,
                None if f.composes_left_out(g.ch) => return false,
                None => {
                    new.insert(g.ch, g);
                }
            }
        }
        f.glyphs.len().saturating_add(new.len()) <= MAX_FILE_GLYPHS && self.count.saturating_add(new.len()) <= MAX_GLYPHS
    }

    /// Gather `glyph` for font `font`, unless it already has one for its character or is full:
    /// whether it was gathered.
    pub fn add(&mut self, font: usize, glyph: FileGlyph) -> bool {
        if self.count >= MAX_GLYPHS {
            return false;
        }
        if let Some(f) = self.fonts.get_mut(font)
            && f.glyphs.len() < MAX_FILE_GLYPHS
            && !f.chars.contains_key(&glyph.ch)
        {
            f.chars.insert(glyph.ch, f.glyphs.len());
            for part in composing_characters(glyph.ch) {
                f.composed_of.entry(part).or_default().push(glyph.ch);
            }
            f.glyphs.push(glyph);
            self.count += 1;
            return true;
        }
        false
    }

    /// Leave `chars` out of font `font`, so that they show in the fallback font: whether that can be
    /// done, as the font has a glyph for none of them, and neither it nor `beside`, the glyphs to
    /// gather next, has the composed letter of a letter and marks left out.
    pub fn leave_out(&mut self, font: usize, chars: HashSet<char>, beside: &[FileGlyph]) -> bool {
        let Some(f) = self.fonts.get_mut(font) else { return false };
        if chars.is_empty() {
            return true;
        }
        let parts: HashSet<char> = chars.iter().flat_map(|&ch| composing_characters(ch).into_iter().chain([ch])).collect();
        // What was left out before was checked then.
        let is_new = |part: &char| !f.left_out_parts.contains(part) || (chars.contains(part) && !f.left_out.contains(part));
        let mut composed = parts.iter().filter(|part| is_new(part)).filter_map(|part| f.composed_of.get(part)).flatten().copied();
        let taken = chars.iter().any(|ch| f.chars.contains_key(ch))
            || beside.iter().any(|g| f.composes_with(g.ch, &chars, &parts))
            || composed.any(|ch| f.composes_with(ch, &chars, &parts));
        if !taken {
            f.left_out_parts.extend(parts);
            f.left_out.extend(chars);
        }
        !taken
    }

    /// Whether font `font` has a glyph for `ch`.
    pub fn has(&self, font: usize, ch: char) -> bool {
        self.fonts.get(font).is_some_and(|f| f.chars.contains_key(&ch))
    }

    /// The bytes of the outlines gathered.
    #[cfg(test)]
    pub fn outline_bytes(&self) -> usize {
        self.fonts.iter().flat_map(|f| &f.glyphs).map(|g| std::mem::size_of_val(g.outline.elements())).sum()
    }

    /// The fonts built from the glyphs gathered, stored in `images` under their content keys:
    /// family and style → the font's key. Each font has a PostScript name of its own.
    pub fn keep(mut self, images: &mut BTreeMap<String, ImageBlob>) -> HashMap<(String, String), String> {
        vectorcraft_text::separate_file_font_names(self.fonts.iter_mut().map(|f| &mut f.info));
        let mut kept = HashMap::new();
        for f in self.fonts {
            let Some(bytes) = build_file_font(&f.info, &f.glyphs) else { continue };
            let key = store(images, &ImageBlob::new(FILE_FONT_MIME, bytes));
            kept.insert((f.family, f.style), key);
        }
        kept
    }
}

/// The type among `nodes` (and in their groups) shown in fonts the file carries ([`mark`]), in the
/// families and styles `kept` holds fonts for (family and style → the font's blob in `images`):
/// drawn in them while its text is the file's, and laid out again for its bounds. Type in a font
/// the file only names keeps the fallback font, also where its family and style are the same.
pub(crate) fn keep_file_fonts(nodes: &mut [Arc<Node>], kept: &HashMap<(String, String), String>, images: &BTreeMap<String, ImageBlob>) {
    if kept.is_empty() {
        return;
    }
    let db = vectorcraft_text::FontDb::global();
    for n in nodes.iter_mut() {
        if n.children().is_some_and(|c| !c.is_empty())
            && let Some(children) = Arc::make_mut(n).children_mut()
        {
            keep_file_fonts(children, kept, images);
        }
        let NodeKind::Text(t) = &n.kind else { continue };
        if t.file_fonts.is_none() {
            continue;
        }
        let mut fonts: Vec<FileFont> = vec![];
        let mut listed = HashSet::new();
        for r in &t.runs {
            let (family, style) = (&r.style.font_family, &r.style.font_style);
            if let Some(key) = kept.get(&(family.clone(), style.clone()))
                && listed.insert((family, style))
            {
                fonts.push(FileFont { family: family.clone(), style: style.clone(), key: key.clone() });
            }
        }
        if let NodeKind::Text(t) = &mut Arc::make_mut(n).kind {
            if fonts.is_empty() {
                t.file_fonts = None;
                continue;
            }
            t.file_fonts = Some(Box::new(FileFonts::new(fonts, &t.plain_text())));
            db.bind_file_fonts(t, |key| images.get(key));
            t.cached_bounds = Some(vectorcraft_text::layout(db, t).bounds);
        }
    }
}

/// Mark type `t` as shown in a font the file carries, so that [`keep_file_fonts`] gives it the font
/// kept for its family and style (the key is filled in then).
pub(crate) fn mark(t: &mut vectorcraft_doc::TextObject) {
    let fonts = t.runs.first().map(|r| FileFont { family: r.style.font_family.clone(), style: r.style.font_style.clone(), key: String::new() });
    t.file_fonts = Some(Box::new(FileFonts::new(fonts.into_iter().collect(), &t.plain_text())));
}

/// The fonts the PDF part of a PDF-compatible `.ai` carries for type whose fonts aren't available,
/// which its import keeps with its document ([`FileFonts`]), for the type its editing data reads in
/// place of the PDF part's: each by the family and style that type set in the font by its
/// PostScript name takes ([`super::document_font`]), since the editing data names each font by its
/// PostScript name and the PDF part names it by the family its program gives.
#[derive(Default)]
pub struct PageFonts {
    /// Family and style → subsets of one PostScript name and their faces, in page order.
    fonts: HashMap<FontStyle, Vec<PageFont>>,
}

/// A font's family and style.
type FontStyle = (String, String);
/// A font the PDF part carries, and its face.
type PageFont = (ImageBlob, Arc<FontFace>);

/// The family and style the font of PostScript name `name` gives type, when that family and style
/// isn't installed.
fn unavailable_font_style(db: &FontDb, name: &str) -> Option<FontStyle> {
    let (family, style, _) = super::document_font(name, None, None);
    (!db.overrides_file_font(&family, &style)).then_some((family, style))
}

/// Fonts that aren't available, grouped by family and style when only one PostScript name maps there.
/// No family and style named by a font built from several of the file's fonts
/// ([`FontFace::merged_postscript_names`]) has a group: its glyphs are not all of one font.
fn unambiguous_fonts(fonts: impl IntoIterator<Item = PageFont>) -> HashMap<FontStyle, Vec<PageFont>> {
    let db = FontDb::global();
    let mut grouped: HashMap<FontStyle, Option<(String, Vec<PageFont>)>> = HashMap::new();
    for font in fonts {
        let name = font.1.postscript_name();
        let others = font.1.merged_postscript_names();
        if !others.is_empty() {
            for name in others.iter().chain([&name]) {
                if let Some(style) = unavailable_font_style(db, super::text::without_subset_tag(name)) {
                    grouped.insert(style, None);
                }
            }
            continue;
        }
        let name = super::text::without_subset_tag(&name);
        let Some(style) = unavailable_font_style(db, name) else { continue };
        let group = grouped.entry(style).or_insert_with(|| Some((name.to_owned(), vec![])));
        if let Some((first_name, subsets)) = group {
            if first_name.as_str() == name {
                subsets.push(font);
            } else {
                *group = None;
            }
        }
    }
    grouped.into_iter().filter_map(|(style, group)| group.map(|(_, subsets)| (style, subsets))).collect()
}

/// Font keys assigned while binding page fonts, including the blobs this binding added.
#[derive(Default)]
pub(super) struct PageFontBindings {
    keys: HashMap<u32, String>,
    added: HashSet<String>,
}

impl PageFontBindings {
    /// Remove newly stored fonts that no text in the finished document uses.
    pub(super) fn prune_unused(self, doc: &mut Document) {
        let mut unused = self.added;
        if unused.is_empty() {
            return;
        }
        for root in document_art(doc) {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
                if let NodeKind::Text(t) = &n.kind
                    && let Some(fonts) = &t.file_fonts
                {
                    for font in &fonts.fonts {
                        unused.remove(&font.key);
                    }
                }
            });
        }
        for key in unused {
            doc.images.remove(&key);
        }
    }
}

impl PageFonts {
    /// The fonts kept for the type of `page`, the document read from a file's PDF part.
    /// A family and style is usable only when one PostScript name among those fonts maps to it.
    pub fn of(page: &Document) -> PageFonts {
        let mut faces = vec![];
        let mut seen_keys = HashSet::new();
        let mut seen_faces = HashSet::new();
        let db = vectorcraft_text::FontDb::global();
        let mut visit = |n: &Node| {
            if let NodeKind::Text(t) = &n.kind
                && let Some(kept) = &t.file_fonts
            {
                for font in &kept.fonts {
                    if !seen_keys.insert(font.key.clone()) {
                        continue;
                    }
                    let Some(blob) = page.images.get(&font.key).filter(|b| b.mime == FILE_FONT_MIME) else { continue };
                    let Some(face) = db.keep_file_font(blob) else { continue };
                    if !seen_faces.insert(face.id()) {
                        continue;
                    }
                    faces.push((blob.clone(), face));
                }
            }
        };
        for root in document_art(page) {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut visit);
        }
        Self { fonts: unambiguous_fonts(faces) }
    }

    /// Is importing the PDF part worth trying? An unavailable family and style named by
    /// `carried` ([`vectorcraft_pdf::PageWidths::embedded`]) counts when a run in `doc` uses it
    /// without a file font and contains nonempty text, including whitespace. Inline graphics
    /// do not count. [`Self::of`] checks for collisions among the fonts import keeps.
    pub fn wanted_by<'a>(doc: &Document, carried: impl IntoIterator<Item = &'a str>) -> bool {
        fn visit(n: &Node, fonts: &HashSet<FontStyle>) -> bool {
            matches!(&n.kind, NodeKind::Text(t) if t.file_fonts.is_none()
            && t.runs.iter().any(|r| {
                !r.text.is_empty() && r.inline.is_none() && fonts.contains(&(r.style.font_family.clone(), r.style.font_style.clone()))
            })) || n.extras().mask.as_ref().is_some_and(|mask| visit(&mask.art, fonts))
                || n.children().is_some_and(|c| c.iter().any(|c| visit(c, fonts)))
        }
        let db = FontDb::global();
        let fonts = carried.into_iter().filter_map(|name| unavailable_font_style(db, super::text::without_subset_tag(name))).collect::<HashSet<_>>();
        !fonts.is_empty() && document_art(doc).any(|root| visit(root, &fonts))
    }

    /// Does any font group in `doc` contain nonempty text, including whitespace, that a
    /// recovered subset can cover? Inline graphics do not count as text.
    pub fn can_bind_to(&self, doc: &Document) -> bool {
        !self.fonts.is_empty() && document_art(doc).any(|root| self.wants(root, true))
    }

    /// Give the type of `doc` (read from the same file's editing data) whose runs are set in a font
    /// kept here the fonts it is set in, stored among `doc`'s images, as the PDF part's type had
    /// them: drawn in them while its text is the file's ([`FileFonts`]). Type that already has fonts
    /// a file carries keeps them.
    pub fn keep_in(&self, doc: &mut Document) {
        self.keep_in_with(doc, &mut PageFontBindings::default());
    }

    /// [`Self::keep_in`], with the fonts stored so far and their keys in `bindings`.
    pub(super) fn keep_in_with(&self, doc: &mut Document, bindings: &mut PageFontBindings) {
        if self.fonts.is_empty() {
            return;
        }
        let Document { layers, symbols, graph_designs, patterns, images, .. } = doc;
        let roots = layers
            .iter_mut()
            .chain(symbols.iter_mut().map(|s| &mut s.art))
            .chain(graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(patterns.iter_mut().flat_map(|p| &mut p.art));
        for root in roots {
            if self.wants(root, false) {
                self.keep_node(Arc::make_mut(root), images, bindings);
            }
        }
    }

    /// Does `n` or its contents have type that can use a recovered font? With `require_text`,
    /// a matching font group must contain nonempty text outside inline graphics.
    fn wants(&self, n: &Node, require_text: bool) -> bool {
        matches!(&n.kind, NodeKind::Text(t) if t.file_fonts.is_none() && !self.taken(t, require_text).is_empty())
            || n.extras().mask.as_ref().is_some_and(|mask| self.wants(&mask.art, require_text))
            || n.children().is_some_and(|c| c.iter().any(|c| self.wants(c, require_text)))
    }

    /// The fonts kept here that cover the glyphs type `t` needs. With `require_text`,
    /// count only groups with a nonempty, non-inline run, including whitespace-only runs.
    fn taken(&self, t: &TextObject, require_text: bool) -> Vec<(&FontStyle, &PageFont)> {
        let mut groups = vec![];
        let mut indices = HashMap::new();
        for r in &t.runs {
            let (family, style) = (r.style.font_family.as_str(), r.style.font_style.as_str());
            let Some(index) = *indices.entry((family, style)).or_insert_with(|| {
                let (name, candidates) = self.fonts.get_key_value(&(family.to_owned(), style.to_owned()))?;
                let index = groups.len();
                groups.push((name, candidates, GlyphNeeds::default(), false));
                Some(index)
            }) else {
                continue;
            };
            groups[index].3 |= r.inline.is_none() && !r.text.is_empty();
        }
        let group_of = |st: &CharStyle| indices.get(&(st.font_family.as_str(), st.font_style.as_str())).copied().flatten();
        for (st, needs) in GlyphNeeds::by_style(t, |st| group_of(st).is_some()) {
            if let Some(index) = group_of(st) {
                groups[index].2.extend(needs);
            }
        }
        let mut out = vec![];
        for (name, candidates, needs, has_text) in groups {
            if (!require_text || has_text)
                && let Some(font) = candidates.iter().find(|(_, face)| needs.drawn_by(face, &name.0, &name.1, &[t]))
            {
                out.push((name, font));
            }
        }
        out
    }

    /// [`Self::keep_in`] for `n` and what it holds.
    fn keep_node(&self, n: &mut Node, images: &mut BTreeMap<String, ImageBlob>, bindings: &mut PageFontBindings) {
        if let NodeKind::Text(t) = &mut n.kind
            && self.bind_text(t, images, bindings)
        {
            remeasure(t);
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && self.wants(&mask.art, false)
        {
            self.keep_node(Arc::make_mut(&mut mask.art), images, bindings);
        }
        for child in n.children_mut().into_iter().flatten() {
            if self.wants(child, false) {
                self.keep_node(Arc::make_mut(child), images, bindings);
            }
        }
    }

    /// Bind the fonts the page carries for `t` and report whether it took any.
    pub(super) fn bind_text(&self, t: &mut TextObject, images: &mut BTreeMap<String, ImageBlob>, bindings: &mut PageFontBindings) -> bool {
        if self.fonts.is_empty() || t.file_fonts.is_some() {
            return false;
        }
        let PageFontBindings { keys, added } = bindings;
        let mut fonts = vec![];
        for ((family, style), (blob, face)) in self.taken(t, false) {
            let key = keys
                .entry(face.id())
                .or_insert_with(|| {
                    let count = images.len();
                    let key = store(images, blob);
                    if images.len() != count {
                        added.insert(key.clone());
                    }
                    key
                })
                .clone();
            fonts.push(FileFont { family: family.clone(), style: style.clone(), key });
        }
        if fonts.is_empty() {
            return false;
        }
        t.file_fonts = Some(Box::new(FileFonts::new(fonts, &t.plain_text())));
        vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key));
        true
    }
}

/// Measure `t` again in the fonts just bound to it: its layout bounds, baselines and ink.
pub(crate) fn remeasure(t: &mut TextObject) {
    let (lay, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
    t.cached_bounds = Some(lay.bounds);
    t.cached_baselines = lay.baselines();
    t.cached_ink = Some((lay.bounds, ink));
    t.cache_fit(lay.fit_scale);
}

/// The art of `doc`: its layers, and the art of its symbols, graph designs and patterns.
pub(super) fn document_art(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
    doc.layers
        .iter()
        .chain(doc.symbols.iter().map(|s| &s.art))
        .chain(doc.graph_designs.iter().map(|g| &g.art))
        .chain(doc.patterns.iter().flat_map(|p| &p.art))
}

/// Store among `doc`'s images the fonts `page` carries that the type copied from it into `doc`
/// names, under the page's keys, or under new keys (which the type is then pointed at) where
/// `doc` holds other bytes under them.
pub(super) fn keep_copied_page_fonts(doc: &mut Document, page: Option<&Document>) {
    let Some(page) = page.filter(|p| p.images.values().any(|blob| blob.mime == FILE_FONT_MIME)) else { return };
    let mut keys = BTreeSet::new();
    for root in document_art(doc) {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            if let NodeKind::Text(t) = &n.kind
                && let Some(fonts) = &t.file_fonts
            {
                for font in &fonts.fonts {
                    if page.images.get(&font.key).is_some_and(|blob| blob.mime == FILE_FONT_MIME) {
                        keys.insert(font.key.clone());
                    }
                }
            }
        });
    }
    // Fill missing keys before assigning suffixes so each referenced original key stays reserved.
    let mut collisions = vec![];
    for key in keys {
        let Some(blob) = page.images.get(&key) else { continue };
        let kept = doc.images.entry(key.clone()).or_insert_with(|| blob.clone());
        if *kept != *blob {
            collisions.push((key, blob));
        }
    }
    if collisions.is_empty() {
        return;
    }
    let remapped = collisions
        .into_iter()
        .map(|(key, blob)| {
            let new = store_at(&mut doc.images, blob, &key);
            (key, new)
        })
        .collect();
    let Document { layers, symbols, graph_designs, patterns, images, .. } = doc;
    for root in layers
        .iter_mut()
        .chain(symbols.iter_mut().map(|s| &mut s.art))
        .chain(graph_designs.iter_mut().map(|g| &mut g.art))
        .chain(patterns.iter_mut().flat_map(|p| &mut p.art))
    {
        remap_page_fonts(Arc::make_mut(root), images, &remapped);
    }
}

/// Point the type in `n`, and in what it holds, that the page's fonts draw at the keys `remapped`
/// gives those fonts among `images`.
fn remap_page_fonts(n: &mut Node, images: &BTreeMap<String, ImageBlob>, remapped: &HashMap<String, String>) {
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(fonts) = &mut t.file_fonts
    {
        let mut changed = false;
        // A binding to the blob already in this document belongs to its original art.
        let replacements: Vec<_> = fonts
            .fonts
            .iter()
            .filter_map(|font| {
                let new = remapped.get(&font.key)?;
                let owns_existing = fonts
                    .face(&font.key)
                    .zip(images.get(&font.key))
                    .is_some_and(|(face, blob)| blob.mime == FILE_FONT_MIME && face.bytes() == blob.bytes.as_slice());
                (!owns_existing).then(|| (font.key.clone(), new))
            })
            .collect();
        fonts.map_keys(|key| {
            if let Some((_, new)) = replacements.iter().find(|(old, _)| old == &*key) {
                key.clone_from(new);
                changed = true;
            }
        });
        if changed {
            vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key));
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        remap_page_fonts(Arc::make_mut(&mut mask.art), images, remapped);
    }
    for child in n.children_mut().into_iter().flatten() {
        remap_page_fonts(Arc::make_mut(child), images, remapped);
    }
}

/// Store `blob` among `images` under its content key (with a suffix when another blob holds that
/// key) → the key.
fn store(images: &mut BTreeMap<String, ImageBlob>, blob: &ImageBlob) -> String {
    store_at(images, blob, &blob.content_key())
}

/// Store `blob` among `images` under `base` (with a suffix when another blob holds that key) → the
/// key.
fn store_at(images: &mut BTreeMap<String, ImageBlob>, blob: &ImageBlob, base: &str) -> String {
    let mut key = base.to_owned();
    let mut suffix = 1;
    while images.get(&key).is_some_and(|held| held != blob) {
        key = format!("{base}-{suffix}");
        suffix += 1;
    }
    images.entry(key.clone()).or_insert_with(|| blob.clone());
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    fn glyph(ch: char) -> FileGlyph {
        FileGlyph { ch, outline: kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1), advance: 600.0 }
    }

    /// A composed letter doesn't fit a font that leaves out its letter and mark. One without such a mark, or whose letter
    /// isn't left out, does.
    #[test]
    fn a_composed_letter_of_characters_left_out_does_not_fit() {
        for (left_out, ch, fits) in [
            (vec!['e', '\u{301}'], 'é', false),
            (vec!['ê', '\u{301}'], 'ế', false),
            (vec!['e', '\u{301}'], 'è', true),
            (vec!['a', '\u{301}'], 'é', true),
            (vec!['e', 'á'], 'é', true),
            (vec![], 'é', true),
        ] {
            let mut fonts = FileFontGlyphs::default();
            let font = fonts.font("Page Font", "Regular", FileFontInfo::default);
            assert!(fonts.leave_out(font, left_out.iter().copied().collect(), &[]));
            assert_eq!(fonts.fits(font, &[glyph(ch)]), fits, "{ch} beside {left_out:?}");
        }
    }

    /// A letter and its mark aren't left out of a font that has their composed letter or gets it next, also when one of
    /// them is left out already. Nothing is left out then.
    #[test]
    fn a_letter_and_mark_are_not_left_out_beside_their_composed_letter() {
        for (before, ch, chars, free) in [
            (vec![], 'é', vec!['e', '\u{301}'], false),
            (vec!['e'], 'é', vec!['\u{301}'], false),
            (vec!['\u{301}'], 'é', vec!['e'], false),
            (vec![], 'ế', vec!['ê', '\u{301}'], false),
            (vec![], 'è', vec!['e', '\u{301}'], true),
            (vec![], 'é', vec!['a', '\u{301}'], true),
        ] {
            for gathered in [true, false] {
                let mut fonts = FileFontGlyphs::default();
                let font = fonts.font("Page Font", "Regular", FileFontInfo::default);
                assert!(fonts.leave_out(font, before.iter().copied().collect(), &[]));
                if gathered {
                    assert!(fonts.add(font, glyph(ch)));
                }
                let beside = if gathered { vec![] } else { vec![glyph(ch)] };
                assert_eq!(fonts.leave_out(font, chars.iter().copied().collect(), &beside), free, "{chars:?} beside {ch}");
                assert_eq!(fonts.fits(font, &[glyph(chars[0])]), !free, "{chars:?} beside {ch}");
            }
        }
    }

    #[test]
    fn a_ligature_component_cannot_supply_a_standalone_glyph() {
        use vectorcraft_text::{FileLigature, build_merged_file_font};

        let name = ("Page Font".to_owned(), "Regular".to_owned());
        let info = FileFontInfo { family: name.0.clone(), style: name.1.clone(), ..Default::default() };
        let ligatures = [
            FileLigature { text: "fi".to_owned(), outline: glyph('f').outline, advance: 850.0 },
            FileLigature { text: "a b".to_owned(), outline: glyph('a').outline, advance: 900.0 },
        ];
        let bytes = build_merged_file_font(&info, &[], &[glyph('a'), glyph('c'), glyph('i')], &ligatures).unwrap();
        let blob = ImageBlob::new(FILE_FONT_MIME, bytes);
        let face = FontDb::global().keep_file_font(&blob).unwrap();
        assert!(face.covers('f'), "the font maps f for its ligature");
        let page = PageFonts { fonts: HashMap::from([(name.clone(), vec![(blob, face)])]) };
        let style = CharStyle { font_family: name.0, font_style: name.1, ..Default::default() };
        assert!(page.taken(&TextObject::point(kurbo::Point::ORIGIN, "f", style.clone()), false).is_empty());
        assert!(page.taken(&TextObject::point(kurbo::Point::ORIGIN, "a c", style.clone()), false).is_empty());
        assert_eq!(page.taken(&TextObject::point(kurbo::Point::ORIGIN, "fi", style), false).len(), 1);
    }

    /// A letter and a mark that compose into a ligature component are drawn with its empty glyph.
    #[test]
    fn a_composed_ligature_component_cannot_supply_a_standalone_glyph() {
        use vectorcraft_text::{FileLigature, build_merged_file_font};

        let name = ("Page Font".to_owned(), "Regular".to_owned());
        let info = FileFontInfo { family: name.0.clone(), style: name.1.clone(), ..Default::default() };
        let ligatures = [FileLigature { text: "éf".to_owned(), outline: glyph('f').outline, advance: 850.0 }];
        let style = CharStyle { font_family: name.0.clone(), font_style: name.1.clone(), ..Default::default() };
        for split in [false, true] {
            let mut glyphs = vec![glyph('c'), glyph('e')];
            let mut t = TextObject::point(kurbo::Point::ORIGIN, "e\u{301}", style.clone());
            if split {
                glyphs.push(glyph('\u{301}'));
                t.runs[0].text = "e".into();
                let other = CharStyle { font_family: "Other Font".to_owned(), ..style.clone() };
                t.runs.push(vectorcraft_doc::TextRun::new("", other));
                t.runs.push(vectorcraft_doc::TextRun::new("\u{301}", style.clone()));
            }
            let bytes = build_merged_file_font(&info, &[], &glyphs, &ligatures).unwrap();
            let blob = ImageBlob::new(FILE_FONT_MIME, bytes);
            let face = FontDb::global().keep_file_font(&blob).unwrap();
            assert!(face.covers('é'), "the font maps é for its ligature");
            assert_eq!(face.covers('\u{301}'), split);
            let page = PageFonts { fonts: HashMap::from([(name.clone(), vec![(blob, face)])]) };
            assert!(page.taken(&t, false).is_empty(), "split runs: {split}");
            assert_eq!(page.taken(&TextObject::point(kurbo::Point::ORIGIN, "ec", style.clone()), false).len(), 1);
        }
    }

    /// A glyph too far out to be written isn't in the kept font, so the license of its program doesn't
    /// restrict the font, whether it is shown before or after the glyphs the font has. With a glyph
    /// that is written beside it, it does.
    #[test]
    fn a_glyph_that_is_not_written_does_not_restrict_the_font() {
        let far = |ch| FileGlyph { ch, outline: kurbo::Rect::new(0.0, 0.0, 16_000.0, 500.0).to_path(0.1), advance: 600.0 };
        let (editable, restricted) = (Some(0x0008), Some(0x0002));
        for (programs, want) in [
            ([(vec![glyph('H')], editable), (vec![far('I')], restricted)], editable),
            ([(vec![far('I')], restricted), (vec![glyph('H')], editable)], editable),
            ([(vec![glyph('H')], editable), (vec![far('I'), glyph('J')], restricted)], restricted),
        ] {
            let mut g = FileFontGlyphs::default();
            let first = programs[0].1;
            let f = g.font("F", "Regular", || FileFontInfo { fs_type: first, ..Default::default() });
            for (glyphs, fs_type) in programs {
                g.restrict(f, fs_type, &glyphs);
                for glyph in glyphs {
                    assert!(g.add(f, glyph));
                }
            }
            assert_eq!(g.fonts[f].info.fs_type, want, "first with {first:?}");
        }
    }

    /// A font full of glyphs takes no new character, so a string that needs one doesn't fit (it
    /// comes in as outlines rather than as type the kept font can't draw); its own characters
    /// still fit.
    #[test]
    fn a_full_font_takes_no_new_character() {
        let mut g = FileFontGlyphs::default();
        let f = g.font("F", "Regular", FileFontInfo::default);
        let chars: Vec<char> = (0x10000u32..).filter_map(char::from_u32).take(MAX_FILE_GLYPHS).collect();
        for &c in &chars {
            g.add(f, glyph(c));
        }
        assert!(g.fits(f, &[glyph(chars[0]), glyph(chars[1])]));
        assert!(!g.fits(f, &[glyph(chars[0]), glyph('A')]));
    }

    /// A glyph whose advance the kept font would store as another width doesn't fit: the type is
    /// spaced by the file's advances.
    #[test]
    fn a_glyph_with_an_advance_the_font_cannot_hold_does_not_fit() {
        let mut g = FileFontGlyphs::default();
        let f = g.font("F", "Regular", FileFontInfo::default);
        for (advance, fits) in [(30_000.0, true), (40_000.0, false), (-100.0, false)] {
            assert_eq!(g.fits(f, &[FileGlyph { advance, ..glyph('A') }]), fits, "{advance}");
        }
    }

    /// A long string of one character compares each glyph with that character's once, not with
    /// every one before it: a quarter of a million of them fit at once, with fewer comparisons
    /// than glyphs.
    #[test]
    fn a_long_string_of_one_character_fits_in_linear_time() {
        let n = 250_000;
        let mut g = FileFontGlyphs::default();
        let f = g.font("F", "Regular", FileFontInfo::default);
        let before = COMPARED.get();
        assert!(g.fits(f, &vec![glyph('A'); n]));
        let compared = COMPARED.get() - before;
        assert!(compared < u64::try_from(n).unwrap(), "{n} glyphs: {compared} comparisons");
    }
}
