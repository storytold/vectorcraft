use craft::font_catalog::{FaceInfo, Match, Source};
use craft::font_instructions::FaceOutlines;
#[cfg(not(target_arch = "wasm32"))]
use unicode_script::{Script, UnicodeScript};

#[cfg(not(target_arch = "wasm32"))]
use super::build::{StyleAsked, rank_order};
use super::build::{answers_style, instanced, style_distance};
use super::document::{find_in, names_style};
#[cfg(not(target_arch = "wasm32"))]
use super::face::file_stamp;
use super::face::{FALLBACK_FAMILY, FontFace, MAX_LIVE_INSTANCES, Variation, VariationAxis};
#[cfg(not(target_arch = "wasm32"))]
use super::file_coverage::{FileCoverage, file_covers, file_has_face, file_shapes};
use super::glyph_pen::{FlipPen, svg_drawn};
#[cfg(not(target_arch = "wasm32"))]
use super::names::SYSTEM_FALLBACKS;
use super::names::{norm, norm_chars, script_families, script_gsub_tags};
#[cfg(not(target_arch = "wasm32"))]
use super::scan::{cataloged_face_names, cataloged_fonts, faces_by_file};
use super::traits::{Alias, FontMatch, FontTraits, regular_rank};
use super::{Arc, BezPath, CANONICAL_CACHE_MAX, Color, ColourContent, FontDb, GlyphImage, NEXT_ID, OUTLINE_CACHE_MAX, Ordering};

/// Whether text in `n` or in its opacity masks has file fonts. `searched` holds the art of the masks searched so
/// far, unchanged, with itself as the result where it has such text: a mask that objects share is searched once.
fn has_file_fonts(n: &vectorcraft_doc::Node, searched: &mut vectorcraft_doc::ChangedMasks) -> bool {
    matches!(&n.kind, vectorcraft_doc::NodeKind::Text(t) if t.file_fonts.is_some())
        || n.extras()
            .mask
            .as_ref()
            .is_some_and(|mask| searched.changed(&mask.art, |art, searched| has_file_fonts(art, searched).then(|| Arc::clone(art))).is_some())
        || n.children().is_some_and(|children| children.iter().any(|child| has_file_fonts(child, searched)))
}

/// The longest font file searched for a missing character.
#[cfg(not(target_arch = "wasm32"))]
const MAX_SEARCHED: u64 = 40 << 20;

/// Keeps `other`'s variable flag in `traits`, and its likeness when it is nearer an upright
/// Regular.
fn merge_traits(traits: &mut FontTraits, other: &FontTraits) {
    traits.variable |= other.variable;
    if regular_rank(&other.likeness) < regular_rank(&traits.likeness) {
        traits.likeness = other.likeness;
    }
}

/// A family's traits from its `loaded` faces with its `installed` ones merged in, or either alone.
fn with_installed(loaded: Option<FontTraits>, installed: Option<FontTraits>) -> FontTraits {
    match (loaded, installed) {
        (Some(mut traits), Some(found)) => {
            merge_traits(&mut traits, &found);
            traits
        }
        (loaded, installed) => loaded.or(installed).unwrap_or_default(),
    }
}

/// The traits of the loaded faces of each family, or of `only` that family, keyed by the family's
/// name in ASCII lowercase: the first face's, with the other faces merged in ([`merge_traits`]).
fn loaded_traits(faces: &[Arc<FontFace>], only: Option<&str>) -> std::collections::HashMap<String, FontTraits> {
    let mut found = std::collections::HashMap::<String, FontTraits>::new();
    for f in faces.iter().filter(|f| only.is_none_or(|o| f.family.eq_ignore_ascii_case(o))) {
        match found.entry(f.family.to_ascii_lowercase()) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(f.traits);
            }
            std::collections::hash_map::Entry::Occupied(mut e) => merge_traits(e.get_mut(), &f.traits),
        }
    }
    found
}

impl FontDb {
    /// The traits of the installed `family`: variable when any of its faces is; the rest those
    /// of its face nearest an upright Regular ([`regular_rank`]), read from the tables of that
    /// face's file as the face's own when loaded, without loading it. `None` when it isn't
    /// installed, and on wasm.
    // PLAN: decision q358 C reads these from the catalog's scan records. `FaceInfo::family_class` and `panose` give the class's OS/2 inputs, but not the names, Unicode ranges and Thai characters `FontTraits::of` (traits.rs) also reads, nor the x-height, cap height, average width and italic angle of `FontLikeness`; once the records carry those, this reads `FaceInfo` and the file read goes.
    pub(crate) fn installed_traits(&self, family: &str) -> Option<FontTraits> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = family;
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let catalog = self.lookup_catalog();
            let faces = catalog.styles(family);
            let off = |f: &craft::font_catalog::FaceInfo| (f.italic, (f.weight - 400.0).abs());
            let nearest = faces.iter().min_by(|a, b| {
                let ((ai, aw), (bi, bw)) = (off(a), off(b));
                ai.cmp(&bi).then(aw.total_cmp(&bw))
            })?;
            nearest.path.as_ref()?;
            let read = cataloged_face_names(catalog, nearest);
            let mut traits =
                read.iter().filter(|s| s.family.eq_ignore_ascii_case(&nearest.family)).map(|s| s.traits).min_by_key(|t| regular_rank(&t.likeness))?;
            traits.variable = faces.iter().any(|f| f.variable);
            Some(traits)
        }
    }

    /// Is `family` an installed family's own name (any ASCII case)?
    fn is_installed(&self, family: &str) -> bool {
        self.lookup_catalog().family(family).is_some_and(|f| f.eq_ignore_ascii_case(family))
    }

    /// The family's own name and the style for a name given in a document: any of a family's
    /// names (`ヒラギノ角ゴシック` is Hiragino Sans), a legacy family name (`Hiragino Sans W6` with its
    /// legacy style names the W6 face), a full name (name ID 4) or a PostScript name
    /// (`HiraginoSans-W6`, as PDF and `.ai` files name fonts). Case and anything but letters and
    /// digits are ignored. An unknown name is returned unchanged.
    pub fn canonical(&self, family: &str, style: &str) -> (String, String) {
        if self.is_loaded(family) || self.is_installed(family) {
            return (family.to_string(), style.to_string());
        }
        // An answer without the installed fonts is not kept.
        if self.answers_without_installed() {
            return self.canonical_alias(family, style);
        }
        // The lock is held until the answer is kept, and [`FontDb::changed`] waits for it: an
        // answer found from the fonts before a change is cleared by that change.
        let mut cache = self.canonical_cache.lock().unwrap_or_else(|e| e.into_inner());
        let key = (family.to_string(), style.to_string());
        if let Some(answer) = cache.get(&key) {
            return answer.clone();
        }
        let answer = self.canonical_alias(family, style);
        if cache.len() >= CANONICAL_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, answer.clone());
        answer
    }

    /// Finds [`FontDb::canonical`]'s answer for a name that is neither a loaded nor an installed
    /// family among the loaded faces' and the installed fonts' other names.
    fn canonical_alias(&self, family: &str, style: &str) -> (String, String) {
        let key = norm(family);
        let found: Vec<Alias> =
            self.read_faces().iter().flat_map(|f| Alias::of(&f.family, &f.style, &f.keys)).filter(|(k, _)| *k == key).map(|(_, a)| a).collect();
        // The installed face the name gives: by a family name in its family, by a legacy family
        // name with its legacy style, by a full or PostScript name whatever the style.
        let installed = self.lookup_catalog().resolve(family, style);
        let ns = norm(style);
        // A family and style split from a PostScript name by an importer that didn't have the font
        // (`Honoka-Mincho` → Honoka, Mincho): once it is installed, the face of that PostScript
        // name, which is its own family and style (ほのか明朝, Regular).
        if found.is_empty() && installed.is_none() && !ns.is_empty() {
            let joined = format!("{key}{ns}");
            let face = |a: &Alias| a.paired.is_none() && a.style.is_some();
            let ps = self
                .read_faces()
                .iter()
                .flat_map(|f| Alias::of(&f.family, &f.style, &f.keys))
                .find(|(k, a)| *k == joined && face(a))
                .map(|(_, a)| (a.family, a.style.unwrap_or_else(|| style.to_string())));
            if let Some(answer) = ps.or_else(|| self.cataloged_postscript(&joined).map(|f| (f.family, f.style))) {
                return answer;
            }
        }
        // A family name keeps the style asked for; a legacy pair names its face; a full or
        // PostScript name its face whatever style is asked for.
        if let Some(a) = found.iter().find(|a| a.style.is_none()) {
            return (a.family.clone(), style.to_string());
        }
        if let Some(installed_family) = self.lookup_catalog().family(family) {
            return (installed_family, style.to_string());
        }
        if let Some(a) = found.iter().find(|a| a.paired.as_ref().is_some_and(|p| *p == ns) || a.paired.is_none()) {
            return (a.family.clone(), a.style.clone().unwrap_or_else(|| style.to_string()));
        }
        match (installed, found.first()) {
            (Some((face, Match::Exact)), _) => (face.family, face.style),
            (_, Some(a)) => (a.family.clone(), style.to_string()),
            // A legacy family name whose legacy style isn't the one asked for: the face of the
            // PostScript name it reads as, if any, else its family in the style asked for.
            (Some((face, _)), None) => match self.cataloged_postscript(family) {
                Some(named) => (named.family, named.style),
                None => (face.family, style.to_string()),
            },
            (None, None) => self.document_canonical(family, style).unwrap_or_else(|| (family.to_string(), style.to_string())),
        }
    }

    /// The kind of `family` (whether it sets Japanese, its class), for font menu filters: from a
    /// loaded face, else from the installed fonts. Variable when any of its faces, loaded or
    /// installed, is: a family may install static files beside a variable one. No font is loaded:
    /// of an installed family, the tables of the file of its face nearest Regular are read, and a
    /// loaded family doesn't start the scan. A composite font takes its base font's. Its likeness
    /// is the one of its face nearest an upright Regular, loaded or installed.
    pub fn family_traits(&self, family: &str) -> FontTraits {
        let base = self.composite_base(family);
        self.installed_family_traits(base.as_ref().map_or(family, |(base, _)| base))
    }

    /// [`FontDb::family_traits`] of the font of the name, also when a composite font hides it.
    pub fn installed_family_traits(&self, family: &str) -> FontTraits {
        let traits_of = |faces: &[Arc<FontFace>]| loaded_traits(faces, Some(family)).remove(&family.to_ascii_lowercase());
        let loaded = traits_of(&self.read_faces());
        // Of a loaded family, what the scan found once it has run, without starting it.
        let installed = if loaded.is_none() || self.catalog.is_ready() { self.installed_traits(family) } else { None };
        if loaded.is_none() && installed.is_none() {
            return traits_of(&self.document_faces()).unwrap_or_default();
        }
        with_installed(loaded, installed)
    }

    /// The name [`family_traits`](Self::family_traits) takes `family`'s traits by, in ASCII
    /// lowercase: a composite font's base font's.
    fn traits_key(&self, family: &str) -> String {
        match self.composite_base(family) {
            Some((base, _)) => base.to_ascii_lowercase(),
            None => family.to_ascii_lowercase(),
        }
    }

    /// `families` ordered by how alike they look to `family` (Show Similar Fonts): `family` itself
    /// first when listed, then the families that set the same script as it (Japanese, Thai or
    /// neither, as [`FontTraits`] tells), then the others, each group nearest first by
    /// [`FontLikeness::distance`](super::FontLikeness::distance) of their
    /// [`family_traits`](Self::family_traits), a family of another kind ([`FontTraits::class`])
    /// counting 2 further. A family that shares none of those numbers with `family` comes after
    /// every family that shares one in its group. Families equally far keep their order in
    /// `families`. Loads no font, as `family_traits` does not.
    pub fn similar_families(&self, family: &str, families: &[String]) -> Vec<String> {
        let base = self.family_traits(family);
        let script = |t: &FontTraits| {
            if t.japanese {
                0
            } else if t.thai {
                1
            } else {
                2
            }
        };
        // Every family's traits from one pass over the loaded faces and the installed fonts, as
        // `family_traits` finds them; composite fonts are resolved before any lock is held.
        let keys: Vec<String> = families.iter().map(|f| self.traits_key(f)).collect();
        let loaded = loaded_traits(&self.read_faces(), None);
        // Only loaded families: what the scan found once it has run, without starting it.
        let installed = keys.iter().any(|k| !loaded.contains_key(k)) || self.catalog.is_ready();
        let documents = loaded_traits(&self.document_faces(), None);
        let mut keyed: Vec<(bool, f32, &String)> = families
            .iter()
            .zip(&keys)
            .map(|(f, key)| {
                let found = if installed { self.installed_traits(key) } else { None };
                let loaded = loaded.get(key).copied().or_else(|| documents.get(key).copied().filter(|_| found.is_none()));
                let traits = with_installed(loaded, found);
                let d = if f.eq_ignore_ascii_case(family) {
                    -1.0
                } else {
                    base.likeness.distance(&traits.likeness) + if traits.class == base.class { 0.0 } else { 2.0 }
                };
                (script(&traits) != script(&base), d, f)
            })
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        keyed.into_iter().map(|(_, _, f)| f.clone()).collect()
    }

    /// [`face`](Self::face) by any of the family's names ([`canonical`](Self::canonical)), and how
    /// it matched. A composite font matches as its base font does ([`Self::composite_base`]).
    pub fn resolve(&self, family: &str, style: &str) -> Option<(Arc<FontFace>, FontMatch)> {
        match self.composite_base(family) {
            Some((base, base_style)) => self.resolve_installed(&base, &base_style),
            None => self.resolve_installed(family, style),
        }
    }

    /// [`Self::resolve`] of a loaded or installed font, or one a document uses from a file of its own,
    /// also when a composite font has its name.
    fn resolve_installed(&self, family: &str, style: &str) -> Option<(Arc<FontFace>, FontMatch)> {
        let (family, style) = self.canonical(family, style);
        let f = self.installed_face(&family, &style)?;
        let m = if !f.family.eq_ignore_ascii_case(&family) {
            FontMatch::Missing
        } else if answers_style(&f.style, &style) || f.keys.styles.contains(&norm(&style)) {
            FontMatch::Exact
        } else {
            FontMatch::Style
        };
        Some((f, m))
    }

    /// The installed face whose PostScript name is `name` (`HiraginoSans-W3`; any case), loaded
    /// from the system fonts if need be, else the font of that name a document uses from a file of its
    /// own ([`Self::use_document_fonts`]). `None` when no font has the name.
    pub fn find_postscript(&self, name: &str) -> Option<Arc<FontFace>> {
        self.installed_postscript(name).or_else(|| {
            let key = norm(name);
            self.document_faces().into_iter().find(|f| !key.is_empty() && f.keys.postscript.contains(&key))
        })
    }

    /// [`Self::find_postscript`] without the fonts documents use from files of their own.
    pub fn installed_postscript(&self, name: &str) -> Option<Arc<FontFace>> {
        let key = norm(name);
        if key.is_empty() {
            return None;
        }
        let loaded = |db: &FontDb| db.read_faces().iter().find(|f| f.keys.postscript.contains(&key)).cloned();
        if let Some(f) = loaded(self) {
            return Some(f);
        }
        if let Some(face) = self.cataloged_postscript(name) {
            // The file may have been removed or changed since the scan: no loaded face has the name then.
            let _ = self.installed_face(&face.family, &face.style);
            return loaded(self);
        }
        None
    }

    /// Every loaded, installed, or document face with PostScript name `name`
    /// (ignoring case and anything but letters and digits), the first loaded match first,
    /// then the others in load order, with document faces last, at most 16 in all: copies of one font in
    /// other families (`SampleSerif` beside `Sample Serif`) or versions, and names that differ
    /// only in case. Each family that has one is loaded from the system fonts whole, as
    /// [`versions`](Self::versions) loads one. Empty when no face has the name.
    pub fn postscript_faces(&self, name: &str) -> Vec<Arc<FontFace>> {
        self.postscript_candidates(name).faces().to_vec()
    }

    /// The (family, style) of the installed face whose PostScript name is `name` (ignoring ASCII
    /// case). Documents name fonts this way, and a family can hold hyphens
    /// ("Rounded-X-Mplus-1c-black" is Rounded-X M+ 1c, black), so the name can't be split.
    pub fn by_postscript_name(&self, name: &str) -> Option<(String, String)> {
        self.cataloged_postscript(name).map(|f| (f.family, f.style))
    }

    /// The cataloged face of PostScript name `name`: an installed face before a bundled face of another family with the
    /// same name, as the installed faces alone answered before the bundled ones were cataloged.
    fn cataloged_postscript(&self, name: &str) -> Option<FaceInfo> {
        let catalog = self.lookup_catalog();
        let face = catalog.by_postscript_name(name)?;
        if face.source != Source::Bundled {
            return Some(face);
        }
        let key = norm(name);
        let named = |f: &&FaceInfo| f.source != Source::Bundled && f.postscript_name.as_deref().is_some_and(|p| norm(p) == key);
        Some(catalog.faces().iter().find(named).cloned().unwrap_or(face))
    }

    /// Load the files of the installed `family`, every cataloged version of its faces included,
    /// adding all their faces at once ([`Self::add_fonts`]). Returns whether the family is loaded now: by this call, or by another
    /// thread meanwhile.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_cataloged(&self, family: &str) -> bool {
        self.read_cataloged(family).0
    }

    /// [`Self::load_cataloged`], and whether every file it looked at gave bytes.
    #[cfg(not(target_arch = "wasm32"))]
    fn read_cataloged(&self, family: &str) -> (bool, bool) {
        let unread = std::cell::Cell::new(false);
        let unread_ref = &unread;
        let catalog = self.lookup_catalog();
        let faces = catalog.styles(family);
        let files = faces_by_file(faces.iter().flat_map(|f| catalog.versions(f)));
        // Each file's size and time are read before its bytes, so a file written meanwhile is seen
        // as changed by the next rescan ([`FontDb::load_system_fonts`]). A file that gives no bytes
        // (removed, no longer readable since the stamp, or outside the confined folder it was found
        // in) still has its stamp checked, with no bytes: when it changed, none of the family's faces
        // join and the next lookup reads the files again.
        let files = files.into_iter().flat_map(|(p, faces)| {
            let stamp = file_stamp(&p);
            #[cfg(test)]
            super::traits::file_stamped(&p);
            let mut read = cataloged_fonts(catalog, &faces, u64::MAX).fonts;
            if read.is_empty() {
                unread_ref.set(true);
                read.push(Vec::new());
            }
            read.into_iter().map(move |data| (data, Some(p.clone()), stamp))
        });
        let loaded = self.add_fonts(files) > 0 || self.is_loaded(family);
        (loaded, !unread.get())
    }

    /// Resolve a family + style to a face, falling back to the closest style of the family,
    /// then to an installed metric substitute on Linux, then to Source Sans 3. `None`
    /// only if no font at all is loaded (the bundled fonts failed to parse, or were left out with
    /// the `bundled-fonts` feature and none was added), in which case text has no glyphs. A
    /// composite font gives its base font's face ([`Self::composite_base`]).
    pub fn face(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        match self.composite_base(family) {
            Some((base, base_style)) => self.installed_face(&base, &base_style),
            None => self.installed_face(family, style),
        }
    }

    /// [`Self::face`] of a loaded or installed font, also when a composite font has its name. A
    /// composite font's base is looked up here once, so one named like [`FALLBACK_FAMILY`], which
    /// a part set in a composite font stands for, can't lead back to itself.
    pub(super) fn installed_face(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let (family, style) = self.canonical(family, style);
        let (family, style) = (family.as_str(), style.as_str());
        let found = self.named_face(family, style);
        #[cfg(target_os = "linux")]
        let found =
            found.or_else(|| craft::font_catalog::metric_family_candidates(family).iter().find_map(|candidate| self.named_face(candidate, style)));
        found
            .or_else(|| self.find(FALLBACK_FAMILY, style))
            .or_else(|| self.find(FALLBACK_FAMILY, "Regular"))
            .or_else(|| self.read_faces().first().cloned())
    }

    /// Find a canonical family and its best style without substituting another family. A font a
    /// document uses from a file of its own ([`FontDb::use_document_fonts`]) answers only for a style
    /// that no loaded or installed face has by name, or for a family that has none.
    fn named_face(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let own = self.own_named_face(family, style);
        if own.as_ref().is_some_and(|f| names_style(f, style)) {
            return own;
        }
        match find_in(&self.document_faces(), family, style) {
            Some(f) if own.is_none() || names_style(&f, style) => Some(f),
            _ => own,
        }
    }

    /// [`Self::named_face`] among the loaded and installed fonts alone.
    fn own_named_face(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let found = self.find(family, style);
        if found.as_ref().is_some_and(|f| norm(&f.style) == norm(style)) {
            return found;
        }
        // The family, or this style of it, is installed but not loaded yet. Looked for again
        // whether or not this call loaded it: another thread may have just done so (then this
        // load adds nothing, but the face is there).
        #[cfg(not(target_arch = "wasm32"))]
        {
            if found.is_none() || self.is_cataloged(family, style) {
                self.load_cataloged(family);
                if let Some(f) = self.find(family, style) {
                    return Some(f);
                }
            } else if found.as_ref().is_some_and(|f| self.nearer_installed(family, style, f)) {
                // A loaded face stands in, but an installed one ranks nearer: this thread reads the
                // family's files, as above, and records them as read once they were.
                self.load_family_for_style(family);
                if let Some(f) = self.find(family, style) {
                    return Some(f);
                }
            }
        }
        found
    }

    /// The requested [`FontFace::version`] of the family and style selected by [`FontDb::face`].
    /// Search loaded and installed faces first, and documents' own faces only if the selected face
    /// is a document's own. Return the selected face if no version is requested or found.
    pub fn face_version(&self, family: &str, style: &str, version: Option<&str>) -> Option<Arc<FontFace>> {
        let face = self.face(family, style)?;
        let Some(version) = version.filter(|v| *v != face.version) else { return Some(face) };
        let same =
            |f: &&Arc<FontFace>| f.family.eq_ignore_ascii_case(&face.family) && f.style.eq_ignore_ascii_case(&face.style) && f.version == version;
        if let Some(f) = self.read_faces().iter().find(same) {
            return Some(f.clone());
        }
        // Not loaded: another installed file of the family may hold it.
        self.load_family_files(&face.family);
        let found = self.read_faces().iter().find(same).cloned();
        let found = if found.is_none() && self.is_document_face(face.id) { self.document_faces().iter().find(same).cloned() } else { found };
        Some(found.unwrap_or(face))
    }

    /// [`FontDb::face_version`] for a file that names the type's font: `None` when the family isn't
    /// available, where [`FontDb::face_version`] gives the face of another family that stands in.
    pub fn own_face_version(&self, family: &str, style: &str, version: Option<&str>) -> Option<Arc<FontFace>> {
        self.resolve(family, style).filter(|(_, m)| *m != FontMatch::Missing)?;
        self.face_version(family, style, version)
    }

    /// The loaded and installed versions of `face`'s family and style, `face` itself first.
    /// Include versions from documents' own files only if `face` is a document's own.
    pub fn versions(&self, face: &Arc<FontFace>) -> Vec<Arc<FontFace>> {
        self.load_family_files(&face.family);
        let mut out = vec![face.clone()];
        let other = |f: &&Arc<FontFace>| f.family.eq_ignore_ascii_case(&face.family) && f.style.eq_ignore_ascii_case(&face.style) && f.id != face.id;
        out.extend(self.read_faces().iter().filter(other).cloned());
        if self.is_document_face(face.id) {
            out.extend(self.document_faces().iter().filter(other).cloned());
        }
        out
    }

    /// Load the installed files of `family` once (other versions of faces already loaded from
    /// elsewhere); a no-op on wasm, where no fonts are installed.
    pub(super) fn load_family_files(&self, family: &str) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The family's files are not known yet: a later lookup loads them.
            if self.lacks_installed() {
                return;
            }
            let key = family.to_ascii_lowercase();
            // The guard goes before the files load: a file written again meanwhile clears the set.
            let first = self.version_scanned.write().unwrap_or_else(|e| e.into_inner()).insert(key);
            if first {
                self.load_cataloged(family);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = family;
    }

    /// Is `style` of `family` among the installed fonts?
    #[cfg(not(target_arch = "wasm32"))]
    fn is_cataloged(&self, family: &str, style: &str) -> bool {
        let ns = norm(style);
        self.lookup_catalog().styles(family).iter().any(|f| norm(&f.style) == ns)
    }

    /// Does an installed face of `family` whose style name isn't loaded rank nearer `style` than
    /// the loaded face `stand_in` ([`StyleAsked`], as [`Self::find`] and [`FontDb::closest_style`]
    /// rank faces)? Never once the family is recorded as read since the last rescan
    /// ([`Self::load_family_for_style`]), so a family whose files were all read, but whose nearest
    /// face doesn't load as cataloged, isn't read again for each lookup. While one of its files
    /// can't be read, the family is read again at each lookup that ranks an unloaded face nearer.
    #[cfg(not(target_arch = "wasm32"))]
    fn nearer_installed(&self, family: &str, style: &str, stand_in: &FontFace) -> bool {
        !self.version_scanned.read().unwrap_or_else(|e| e.into_inner()).contains(&family.to_ascii_lowercase())
            && self.nearer_unloaded(family, style, stand_in)
    }

    /// [`Self::nearer_installed`] whether or not the family's files were read.
    #[cfg(not(target_arch = "wasm32"))]
    fn nearer_unloaded(&self, family: &str, style: &str, stand_in: &FontFace) -> bool {
        let asked = StyleAsked::new(style);
        let catalog = self.lookup_catalog();
        let rank = |f: &FaceInfo| asked.rank(f.width, f.weight, f.italic, &f.style);
        // Among the installed faces whose style isn't loaded: one whose style is loaded is left to
        // the loaded face, as Find Font leaves it ([`FontDb::closest_style`]).
        let loaded: std::collections::HashSet<String> =
            self.read_faces().iter().filter(|f| f.family.eq_ignore_ascii_case(family)).map(|f| norm(&f.style)).collect();
        let faces = catalog.styles(family);
        let unloaded = faces.iter().filter(|f| !loaded.contains(&norm(&f.style)));
        unloaded.min_by(|a, b| rank_order(&rank(a), &rank(b))).is_some_and(|nearest| rank_order(&rank(nearest), &asked.face_rank(stand_in)).is_lt())
    }

    /// Load the installed files of `family` on this thread, and record them as all loaded (as
    /// [`Self::load_family_files`] does) when every file gave bytes: a read that added no face
    /// counts. The record covers every style of the family, so a file that couldn't be read keeps
    /// the family unrecorded, and it is read again at the next lookup that ranks one of its faces
    /// nearer (a lookup whose nearest face loaded doesn't read the family again). Nothing is
    /// recorded when the font folders were scanned again, or a font file was found written again,
    /// while the files were read; a rescan forgets the record.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_family_for_style(&self, family: &str) {
        let scans = || (self.sys.lock().unwrap_or_else(|e| e.into_inner()).scans, self.catalog().completed_scans());
        let before = scans();
        let (_, all_read) = self.read_cataloged(family);
        if all_read {
            // Checked under the record's lock, which a rescan takes to clear it, after its count
            // moved: an insert either comes before the clear or sees the new count.
            let mut read = self.version_scanned.write().unwrap_or_else(|e| e.into_inner());
            if scans() == before {
                read.insert(family.to_ascii_lowercase());
            }
        }
    }

    /// The loaded face with [`FontFace::id`] `id` (the face a laid-out glyph came from), an
    /// instanced face ([`Self::instance`]) included.
    pub fn face_by_id(&self, id: u32) -> Option<Arc<FontFace>> {
        self.base_face(id).or_else(|| self.instance_by_id(id)).or_else(|| self.read_file_faces().by_id.get(&id).and_then(std::sync::Weak::upgrade))
    }

    /// The face with id `id` among the loaded ones and the ones documents use from files of their own.
    fn base_face(&self, id: u32) -> Option<Arc<FontFace>> {
        let loaded = self.read_faces().iter().find(|f| f.id == id).cloned();
        loaded.or_else(|| self.document_face_by_id(id))
    }

    /// The faces loaded so far (the bundled fonts and the installed ones type has used), in load
    /// order. Installed fonts that nothing has asked for yet are not among them, nor are the fonts
    /// documents use from files of their own ([`Self::use_document_fonts`]).
    pub fn loaded_faces(&self) -> Vec<Arc<FontFace>> {
        self.read_faces().clone()
    }

    /// The face of character style `st`: [`Self::face_version`] of its font, instanced at its
    /// Variable Font settings ([`Self::instance`]). Where type takes its face: when a host's font
    /// index lists the face and it isn't drawn, it is asked of the host (RFC-0034), and a family that
    /// the web build serves on demand is asked of the app ([`Self::take_demand_faces`]). A lookup that
    /// must ask nothing (a font menu's sample, a check) uses [`Self::face_version`].
    pub fn style_face(&self, st: &vectorcraft_doc::CharStyle) -> Option<Arc<FontFace>> {
        if let Some(id) = st.file_font_id
            && let Some(face) = self.read_file_faces().by_id.get(&id).and_then(std::sync::Weak::upgrade)
        {
            return Some(face);
        }
        let face = self.face_version(&st.font_family, &st.font_style, st.font_version.as_deref());
        // Where type takes its face, a face a host's index lists is asked for (RFC-0034), also
        // when the database has no face to draw it in meanwhile.
        // An installed font may have the face once the scan ends: the layout after it asks.
        if !self.answers_without_installed() {
            self.request_host_face(&st.font_family, &st.font_style, face.as_deref());
        }
        self.ask_for_family(st, face.as_deref());
        Some(self.instance(&face?, &st.font_axes))
    }

    /// The em size characters of style `st` are set at, in `vertical` type or not: its size, or
    /// with a font height reference other than the em box ([`vectorcraft_doc::FontHeightReference`])
    /// the size at which its face ([`Self::style_face`]) has that height
    /// ([`FontFace::font_height`]). The size itself when the face has no such height.
    pub fn em_size(&self, st: &vectorcraft_doc::CharStyle, vertical: bool) -> f64 {
        let reference = st.font_height_reference;
        if reference == vectorcraft_doc::FontHeightReference::EmBox {
            return st.size;
        }
        self.style_face(st).and_then(|f| f.font_height(reference, vertical)).map_or(st.size, |h| st.size / h)
    }

    /// `t` as layout sets it: each run takes its [`Self::em_size`] and the em box as its font
    /// height reference; an inline graphic keeps its size. Explicit leading and baseline shift
    /// stay in points; Auto leading, tracking and kerning follow the em size. `t` itself when every
    /// run measures the em box.
    pub fn font_heights_resolved<'a>(&self, t: &'a vectorcraft_doc::TextObject) -> std::borrow::Cow<'a, vectorcraft_doc::TextObject> {
        use vectorcraft_doc::FontHeightReference;
        if t.runs.iter().all(|r| r.style.font_height_reference == FontHeightReference::EmBox) {
            return std::borrow::Cow::Borrowed(t);
        }
        let mut out = t.clone();
        for r in &mut out.runs {
            if r.inline.is_none() {
                r.style.size = self.em_size(&r.style, t.vertical);
            }
            r.style.font_height_reference = FontHeightReference::EmBox;
        }
        std::borrow::Cow::Owned(out)
    }

    /// `face` with the axis settings `axes` (by tag, in the axes' own units) in place of its own,
    /// each clamped to its axis's range: its outlines, metrics and advances taken there, and its
    /// file embedded instanced there. Tags the font has no axis for are left out. `face` itself
    /// when that changes no setting, and for a static face.
    pub fn instance(&self, face: &Arc<FontFace>, axes: &std::collections::BTreeMap<String, f64>) -> Arc<FontFace> {
        if axes.is_empty() {
            return face.clone();
        }
        let font_axes = face.axes();
        let mut variations = face.variations.clone();
        for (tag, value) in axes {
            let Some(axis) = font_axes.iter().find(|a| a.tag.as_slice() == tag.as_bytes()) else { continue };
            if !value.is_finite() {
                continue;
            }
            let v = (*value as f32).clamp(axis.min.min(axis.max), axis.max.max(axis.min));
            match variations.iter_mut().find(|(t, _)| *t == axis.tag) {
                Some(setting) => setting.1 = v,
                None => variations.push((axis.tag, v)),
            }
        }
        // Every axis at the setting it has in `face`: nothing to instance.
        let at = |vs: &[Variation], a: &VariationAxis| vs.iter().find(|(t, _)| *t == a.tag).map_or(a.default, |(_, v)| *v);
        if font_axes.iter().all(|a| at(&variations, a) == at(&face.variations, a)) {
            return face.clone();
        }
        variations.sort_by_key(|(t, _)| *t);
        let key = (face.id, variations.iter().map(|(t, v)| (*t, v.to_bits())).collect::<Vec<_>>());
        let mut inst = self.instances.lock().unwrap_or_else(|e| e.into_inner());
        let id = match inst.ids.get(&key) {
            Some(id) => *id,
            None => {
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                inst.ids.insert(key, id);
                inst.recipes.insert(id, (face.id, variations.clone()));
                id
            }
        };
        if let Some(f) = inst.live.get(&id) {
            return f.clone();
        }
        let Some(built) = instanced(face, variations, id) else { return face.clone() };
        let built = Arc::new(built);
        if inst.live.len() >= MAX_LIVE_INSTANCES {
            inst.live.clear();
        }
        inst.live.insert(id, built.clone());
        built
    }

    /// The instanced face with id `id` ([`Self::instance`]), built again when it was dropped.
    fn instance_by_id(&self, id: u32) -> Option<Arc<FontFace>> {
        let (base, variations) = {
            let inst = self.instances.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(f) = inst.live.get(&id) {
                return Some(f.clone());
            }
            inst.recipes.get(&id).cloned()?
        };
        let base = self.base_face(base)?;
        let built = Arc::new(instanced(&base, variations, id)?);
        let mut inst = self.instances.lock().unwrap_or_else(|e| e.into_inner());
        // A rescan that dropped the base while the face was built removed its recipe in the same
        // locked step as the live face ([`FontDb::load_system_fonts`]): the face built from the old
        // file is not kept.
        if !inst.recipes.contains_key(&id) {
            return None;
        }
        if inst.live.len() >= MAX_LIVE_INSTANCES {
            inst.live.clear();
        }
        Some(inst.live.entry(id).or_insert(built).clone())
    }

    /// The available family `name` names, ignoring case and anything but letters and digits, as
    /// PostScript names write families ("MicrosoftYaHei" is Microsoft YaHei).
    pub fn find_family(&self, name: &str) -> Option<String> {
        self.family_list().iter().find(|f| norm_chars(f).eq(norm_chars(name))).cloned()
    }

    /// Is `family` available (loaded, installed on the system, used from a document's own file, or a
    /// composite font)?
    pub fn has_family(&self, family: &str) -> bool {
        if self.composite_font(family).is_some() || self.has_installed_family(family) {
            return true;
        }
        let (family, _) = self.canonical(family, "");
        self.document_faces().iter().any(|f| f.family.eq_ignore_ascii_case(&family))
    }

    /// Is `family` available as a loaded or installed font, excluding composite fonts?
    pub fn has_installed_family(&self, family: &str) -> bool {
        let (family, _) = self.canonical(family, "");
        self.is_loaded(&family) || self.is_installed(&family)
    }

    /// The own name of the installed font that `family` names by another spelling: the same letters
    /// and digits (in any case) with other spaces or punctuation. Programs that compare a name as
    /// written need it. `None` for a font's own name, for its other names and for a composite font.
    pub fn respelled_family(&self, family: &str) -> Option<String> {
        if self.composite_font(family).is_some() {
            return None;
        }
        let (own, _) = self.canonical(family, "Regular");
        (!own.eq_ignore_ascii_case(family) && norm_chars(&own).eq(norm_chars(family))).then_some(own)
    }

    pub(crate) fn is_loaded(&self, family: &str) -> bool {
        self.read_faces().iter().any(|f| f.family.eq_ignore_ascii_case(family))
    }

    pub(crate) fn find(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        find_in(&self.read_faces(), family, style)
    }

    /// [`fallback_for_style`](Self::fallback_for_style) for upright Regular text.
    pub(crate) fn fallback_for(&self, c: char, exclude: u32) -> Option<Arc<FontFace>> {
        self.fallback_for_style(c, exclude, 400.0, false)
    }

    /// The face that draws `c` when face `exclude` lacks it, nearest `weight` and `italic` in its
    /// family. Script-specific families come first, followed by [`Self::loaded_fallback`]. On
    /// native, search for an installed shaping face if the script needs shaping and the loaded
    /// choice provides none. If no loaded face covers `c`, search for any installed face that does.
    pub(crate) fn fallback_for_style(&self, c: char, exclude: u32, weight: f32, italic: bool) -> Option<Arc<FontFace>> {
        // Complex scripts take a font made for them, when one is installed, rather than whichever
        // face covering them happened to load first (a display or bitmap face, say).
        let prefer = script_families(c);
        if let Some(f) = self.family_fallback(c, exclude, prefer, weight, italic) {
            return Some(f);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.load_families(c, prefer)
            && let Some(f) = self.family_fallback(c, exclude, prefer, weight, italic)
        {
            return Some(f);
        }
        let tags = script_gsub_tags(c);
        let loaded = self.loaded_fallback(c, exclude, weight, italic);
        if loaded.as_ref().is_some_and(|f| tags.is_empty() || f.has_gsub_script(tags)) {
            return loaded;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Another lookup may have loaded the face while this one searched. Loading no new faces
            // does not mean no face covers the character (as with `face`'s catalog lookup).
            let again = || self.loaded_fallback(c, exclude, weight, italic);
            let mut found = loaded;
            if !tags.is_empty() {
                let shapes = |face: &FontFace| face.id != exclude && face.has_gsub_script(tags);
                self.search_installed(c, &shapes, Some(c.script()));
                found = again().or(found);
            }
            found.or_else(|| {
                self.system_fallback(c);
                again()
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            loaded
        }
    }

    /// The glyph of the first of `characters` that a fallback face covers with a glyph that `draws`,
    /// and that face, nearest `weight` and `italic` in its family. Every character is looked for in
    /// the loaded faces before (native) an installed one is loaded.
    pub(crate) fn drawable_fallback(
        &self,
        characters: &[char],
        exclude: u32,
        weight: f32,
        italic: bool,
        draws: &dyn Fn(&FontFace, u32) -> bool,
    ) -> Option<(Arc<FontFace>, u32)> {
        let loaded = |c: char| {
            let face = self.loaded_fallback_matching(c, exclude, weight, italic, &|f| draws(f, f.glyph_for(c)))?;
            let gid = face.glyph_for(c);
            Some((face, gid))
        };
        let found = characters.iter().find_map(|&c| loaded(c));
        #[cfg(not(target_arch = "wasm32"))]
        let found = found.or_else(|| {
            characters.iter().find_map(|&c| {
                self.system_fallback_matching(c, &|f| draws(f, f.glyph_for(c)));
                loaded(c)
            })
        });
        found
    }

    /// A face that covers `c` for the app's UI. A family made for the script comes first, loaded
    /// or installed, followed by loaded fonts and then installed fonts. An installed shaping face
    /// can take precedence over a loaded face that lacks shaping. Searches are limited between
    /// font scans. Characters no font covers are searched for again after a rescan.
    pub fn face_covering(&self, c: char) -> Option<Arc<FontFace>> {
        self.fallback_for(c, 0)
    }

    /// The loaded face of the first of `families` that covers `c`, nearest `weight` and `italic`.
    fn family_fallback(&self, c: char, exclude: u32, families: &[&str], weight: f32, italic: bool) -> Option<Arc<FontFace>> {
        let faces = self.read_faces();
        families.iter().find_map(|fam| {
            faces
                .iter()
                .filter(|f| f.id != exclude && f.family.eq_ignore_ascii_case(fam) && f.covers(c))
                .min_by(|a, b| style_distance(a, weight, italic).total_cmp(&style_distance(b, weight, italic)))
                .cloned()
        })
    }

    /// Load the first of the installed `families` not loaded yet that covers `c` (with system
    /// fallback on). Returns whether one was loaded.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_families(&self, c: char, families: &[&str]) -> bool {
        if families.is_empty() || !self.sys.lock().unwrap_or_else(|e| e.into_inner()).enabled {
            return false;
        }
        families.iter().any(|fam| !self.is_loaded(fam) && self.load_cataloged(fam) && self.family_fallback(c, 0, &[fam], 400.0, false).is_some())
    }

    /// The nearest face covering `c` in the first eligible family. Faces that shape the script
    /// come first. In each pass, the fallback family comes first, followed by families in load order.
    fn loaded_fallback(&self, c: char, exclude: u32, weight: f32, italic: bool) -> Option<Arc<FontFace>> {
        self.loaded_fallback_matching(c, exclude, weight, italic, &|_| true)
    }

    /// [`Self::loaded_fallback`] among the faces that `accepts` takes. Each face is tried once.
    pub(crate) fn loaded_fallback_matching(
        &self,
        c: char,
        exclude: u32,
        weight: f32,
        italic: bool,
        accepts: &dyn Fn(&FontFace) -> bool,
    ) -> Option<Arc<FontFace>> {
        let faces = self.read_faces().clone();
        let tags = script_gsub_tags(c);
        // The covering faces of each family, whatever the case of its name, with whether they shape
        // the script; the families in load order.
        let mut places = std::collections::HashMap::new();
        let mut families: Vec<Vec<(&Arc<FontFace>, bool)>> = Vec::new();
        for f in faces.iter().filter(|f| f.id != exclude && f.covers(c)) {
            let at = *places.entry(f.family.to_ascii_lowercase()).or_insert(families.len());
            let face = (f, f.has_gsub_script(tags));
            match families.get_mut(at) {
                Some(family) => family.push(face),
                None => families.push(vec![face]),
            }
        }
        let distance = |f: &FontFace| style_distance(f, weight, italic);
        for family in &mut families {
            family.sort_by(|(a, a_shapes), (b, b_shapes)| b_shapes.cmp(a_shapes).then_with(|| distance(a).total_cmp(&distance(b))));
        }
        if let Some(&at) = places.get(&FALLBACK_FAMILY.to_ascii_lowercase()) {
            let fallback = families.remove(at);
            families.insert(0, fallback);
        }
        if !tags.is_empty()
            && let Some((face, _)) = families.iter().flat_map(|family| family.iter().take_while(|(_, shapes)| *shapes)).find(|(f, _)| accepts(f))
        {
            return Some((*face).clone());
        }
        // Shaping faces have already been tried.
        families.into_iter().flatten().find(|(f, shapes)| !shapes && accepts(f)).map(|(f, _)| f.clone())
    }

    /// Load a system font covering `c` (preferred fallback families first, then any cataloged
    /// file under 40 MB). Returns true if one was loaded. Misses are remembered.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn system_fallback(&self, c: char) -> bool {
        self.system_fallback_matching(c, &|_| true)
    }

    /// [`Self::system_fallback`] for a face that covers `c` and that `accepts` takes. A miss is
    /// remembered for `c` alone: every font file searched that covers `c` is loaded then, so a
    /// later search for any face covering `c` finds none that isn't.
    #[cfg(not(target_arch = "wasm32"))]
    fn system_fallback_matching(&self, c: char, accepts: &dyn Fn(&FontFace) -> bool) -> bool {
        self.search_installed(c, accepts, None)
    }

    /// [`Self::system_fallback_matching`], or with `script`, a search for a shaping face when no
    /// loaded choice shapes `c`. The search has a separate limit and loads files with a face that
    /// covers `c` and shapes the script, plus the family's other styles. Misses are kept by script
    /// when the search confirms no installed font lists it, or by character otherwise.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn search_installed(&self, c: char, accepts: &dyn Fn(&FontFace) -> bool, script: Option<Script>) -> bool {
        // Without the installed fonts, nothing is found and no miss is remembered.
        if c.is_control() || c.is_whitespace() || self.answers_without_installed() {
            return false;
        }
        {
            let sys = self.sys.lock().unwrap_or_else(|e| e.into_inner());
            let unshaped = script.is_some_and(|s| sys.unshaped_scripts.contains(&s) || sys.unshaped.contains(&c));
            if !sys.enabled || sys.misses.contains(&c) || unshaped {
                return false;
            }
        }
        if self.lacks_installed() {
            return false;
        }
        let scans = self.sys.lock().unwrap_or_else(|e| e.into_inner()).scans;
        let covered = |db: &FontDb| {
            let faces = db.read_faces().clone();
            faces.iter().any(|f| f.covers(c) && accepts(f))
        };
        // These families are loaded whole, whether or not they shape a script.
        for fam in SYSTEM_FALLBACKS.iter().filter(|_| script.is_none()) {
            if !self.is_loaded(fam) && self.load_cataloged(fam) && covered(self) {
                return true;
            }
        }
        {
            let mut sys = self.sys.lock().unwrap_or_else(|e| e.into_inner());
            let counter = if script.is_some() { &mut sys.shaping_searches } else { &mut sys.file_searches };
            if *counter >= super::names::MAX_FILE_SEARCHES {
                return false;
            }
            *counter += 1;
        }
        let catalog = self.lookup_catalog();
        // The files of the listed faces, each with all its faces: a suitcase font is read by them.
        let listed: std::collections::HashSet<_> = catalog.faces().iter().filter_map(|f| f.path.clone()).collect();
        let faces = catalog.faces_with_versions().into_iter().filter(|f| f.path.as_ref().is_some_and(|p| listed.contains(p)));
        // Does an installed font list `script`, or could one that was not read whole do so?
        let mut may_list_script = false;
        for (p, faces) in faces_by_file(faces) {
            let Ok(meta) = std::fs::metadata(&p) else {
                may_list_script = true;
                continue;
            };
            if meta.len() > MAX_SEARCHED {
                continue;
            }
            let stamp = file_stamp(&p);
            let known = self.sys.lock().unwrap_or_else(|e| e.into_inner()).coverage.get(&p, stamp);
            if let Some(known) = &known {
                let shapes = script.is_none_or(|s| known.shapes(s));
                may_list_script |= shapes;
                if !shapes || !known.covers(c) {
                    continue;
                }
            }
            let (fonts, whole) = self.searched_fonts(catalog, &p, &faces, stamp, scans);
            may_list_script |= !whole;
            for data in fonts {
                may_list_script |= script.is_some_and(|s| file_shapes(&data, s));
                if file_covers(&data, c, script) && self.add_font_from(data, Some(&p), stamp) > 0 && covered(self) {
                    if script.is_some() {
                        self.load_families_in(&p);
                    }
                    return true;
                }
            }
        }
        let mut sys = self.sys.lock().unwrap_or_else(|e| e.into_inner());
        if sys.scans == scans {
            match script {
                None => sys.misses.insert(c),
                Some(_) if may_list_script => sys.unshaped.insert(c),
                Some(script) => sys.unshaped_scripts.insert(script),
            };
        }
        false
    }

    /// Load the other files of the families that have a loaded face from the file at `path`, so that
    /// type takes the family's nearest style and not the first one found.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_families_in(&self, path: &std::path::Path) {
        let families: std::collections::BTreeSet<String> =
            self.read_faces().iter().filter(|f| f.path.as_deref() == Some(path)).map(|f| f.family.clone()).collect();
        for family in families {
            self.load_cataloged(&family);
        }
    }

    /// The font files in the installed file at `path`, which holds `faces` and had `stamp`, read for
    /// [`Self::search_installed`], and whether it was read whole. What a file read whole covers is
    /// kept for the next searches.
    #[cfg(not(target_arch = "wasm32"))]
    fn searched_fonts(
        &self,
        catalog: &craft::font_catalog::Catalog,
        path: &std::path::Path,
        faces: &[FaceInfo],
        stamp: Option<super::face::FileStamp>,
        scans: u64,
    ) -> (Vec<Vec<u8>>, bool) {
        // A suitcase font's fork is read as far as the catalog reads one, a font at a time.
        let (max, count) = if crate::suitcase::is_suitcase(path) {
            (u64::MAX, faces.iter().map(|f| f.index).collect::<std::collections::HashSet<_>>().len())
        } else {
            (MAX_SEARCHED, 1)
        };
        let fonts = cataloged_fonts(catalog, faces, max).fonts;
        let whole = fonts.len() == count && fonts.iter().all(|data| file_has_face(data));
        let sys = || self.sys.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(test)]
        {
            sys().coverage.reads += 1;
        }
        let wanted = whole && sys().coverage.wants(path, stamp);
        if wanted {
            // Read without the lock: a large font takes a while.
            let coverage = FileCoverage::of(&fonts);
            let mut sys = sys();
            if sys.scans == scans {
                sys.coverage.keep(path.to_path_buf(), stamp, coverage);
            }
        }
        (fonts, whole)
    }

    /// Glyph outline in font units, y-down (flipped), cached per (face, glyph).
    pub fn outline(&self, face: &FontFace, gid: u32) -> Arc<BezPath> {
        let key = (face.id, gid);
        if let Some(p) = self.outlines.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return p.clone();
        }
        let p = Arc::new(self.outline_uncached(face, gid));
        let mut cache = self.outlines.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= OUTLINE_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, p.clone());
        p
    }

    /// [`Self::outline`] without the cache: for reading many glyphs once (Retype's index), which
    /// would otherwise push out the outlines the canvas keeps there.
    pub fn outline_uncached(&self, face: &FontFace, gid: u32) -> BezPath {
        let mut pen = FlipPen(BezPath::new());
        if let Some(font) = face.skrifa() {
            let programs = face.programs.get_or_init(|| FaceOutlines::new(font.clone(), face.location.clone()).programs().clone());
            // Keep the prefix emitted before a malformed glyph reports an error.
            let _ = FaceOutlines::with_programs(font, face.location.clone(), programs.clone()).draw(super::GlyphId::new(gid), &mut pen);
        }
        // An outline past MAX_OUTLINE_ELEMENTS comes back empty.
        pen.finish()
    }

    /// Glyph `gid`'s colour bitmap (`sbix`, `CBDT`) in `face`, cached per (face, glyph).
    pub fn glyph_image(&self, face: &FontFace, gid: u32) -> Option<Arc<GlyphImage>> {
        if !face.colour_bitmaps {
            return None;
        }
        let key = (face.id, gid);
        if let Some(i) = self.images.lock().unwrap_or_else(std::sync::PoisonError::into_inner).kept.get(&key) {
            return i.clone();
        }
        let image = face.skrifa().and_then(|f| crate::bitmap::glyph_image(&f, face.upem, gid)).map(Arc::new);
        self.images.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keep(key, image.clone());
        image
    }

    /// Is glyph `gid` of face `face_id` drawn from its SVG document (it has one, and no COLR
    /// layers, which come first)? Writers that draw a font's own glyphs can draw COLR and bitmap
    /// glyphs, not always SVG ones.
    pub fn is_svg_glyph(&self, face_id: u32, gid: u32) -> bool {
        let Some(face) = self.face_by_id(face_id) else { return false };
        face.skrifa().is_some_and(|f| svg_drawn(&face, &f, gid) && crate::svg_glyph::has_document(&f, gid))
    }

    /// Does face `face_id` hold COLR layers or a PNG bitmap for glyph `gid`, which a writer that
    /// draws a font's own glyphs tries before the outline? Only the glyph's own PNG in the font's
    /// first bitmap table counts. A PNG named by an `sbix` dupe or flip record is excluded.
    /// This check leaves reading to the layout, which keeps the outline if the layers or PNG exceed
    /// its limits or can't be read. False for glyphs from an SVG document ([`Self::is_svg_glyph`])
    /// and for an unknown face.
    pub fn has_layers_or_bitmap(&self, face_id: u32, gid: u32) -> bool {
        let Some(face) = self.face_by_id(face_id) else { return false };
        if !face.colour_layers && !face.colour_bitmaps {
            return false;
        }
        face.skrifa().is_some_and(|f| {
            crate::colr::has_colour_glyph(&f, gid)
                || (crate::bitmap::has_png(&f, gid) && !(face.svg_glyphs && crate::svg_glyph::has_document(&f, gid)))
        })
    }

    /// Glyph `gid`'s colour content in `face`, from its COLR layers or else its SVG document, in
    /// the text's `foreground` (fill) and `stroke` colours where it uses them; cached per (face,
    /// glyph), and per text colours for the glyphs that paint with them.
    pub(crate) fn glyph_colour(
        &self,
        face: &FontFace,
        gid: u32,
        foreground: crate::colr::Foreground<'_>,
        stroke: Option<Color>,
    ) -> Option<ColourContent> {
        if !face.colour_layers && !face.svg_glyphs {
            return None;
        }
        let f = face.skrifa()?;
        // COLR first; SVG for glyphs without COLR layers (those whose layers don't read keep their
        // outlines, as in fonts without SVG).
        let svg = svg_drawn(face, &f, gid);
        // Kept without colours, or by the text's colours it uses: the fill, and for SVG art the
        // stroke too.
        let link = if svg { None } else { foreground.link.map(|(name, tint)| (name.to_owned(), tint.to_bits())) };
        let coloured = Some((foreground.color.key(), stroke.filter(|_| svg).map(|c| c.key()), link));
        {
            let cache = self.colours.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(c) = [None, coloured.clone()].iter().find_map(|k| cache.kept.get(&(face.id, gid, k.clone()))) {
                return c.clone();
            }
        }
        let (content, used) = if svg {
            let (art, used) = crate::svg_glyph::svg_glyph(&f, gid, face.upem, foreground.color, stroke);
            (art.map(ColourContent::Art), used)
        } else {
            crate::colr::colour_glyph(&f, face.location(), face.upem, gid, foreground)
        };
        let key = (face.id, gid, if used { coloured } else { None });
        self.colours.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keep(key, content.clone());
        content
    }

    /// What type draws for glyph `gid` of `face` in place of its outline: its COLR layers or its SVG
    /// document ([`Self::glyph_colour`]), else its colour bitmap.
    pub(crate) fn drawn_colour(
        &self,
        face: &FontFace,
        gid: u32,
        foreground: crate::colr::Foreground<'_>,
        stroke: Option<Color>,
    ) -> Option<ColourContent> {
        self.glyph_colour(face, gid, foreground, stroke).or_else(|| self.glyph_image(face, gid).map(ColourContent::Image))
    }

    /// What glyph `gid` of `face` draws in place of its outline in type of the colour `text`, without
    /// a stroke: its layers, its SVG document or its bitmap. `None` for a glyph drawn as its outline.
    pub fn colour_content(&self, face: &FontFace, gid: u32, text: Color) -> Option<ColourContent> {
        self.drawn_colour(face, gid, text.into(), None)
    }

    /// Admit a font resource, sharing its bytes. Its blob and returned face own the admission.
    /// Invalid fonts and the live-face cap return `None`; document keys are never identities.
    pub fn keep_file_font(&self, blob: &vectorcraft_doc::ImageBlob) -> Option<Arc<FontFace>> {
        self.keep_file_font_up_to(blob, super::MAX_FILE_FACES)
    }

    /// Whether `n` more file font faces fit under the live-face cap at the time of the check.
    pub fn has_room_for_file_fonts(&self, n: usize) -> bool {
        let live = self.read_file_faces().by_id.values().filter(|face| face.strong_count() != 0).count();
        n <= super::MAX_FILE_FACES.saturating_sub(live)
    }

    fn keep_file_font_up_to(&self, blob: &vectorcraft_doc::ImageBlob, limit: usize) -> Option<Arc<FontFace>> {
        // Drop this short-lived resource lock before touching registry locks.
        let cached = {
            let mut owner = blob.file_font.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if blob.mime != vectorcraft_doc::FILE_FONT_MIME {
                *owner = None;
                return None;
            }
            if owner.as_ref().is_some_and(|face| !std::ptr::eq(face.bytes(), blob.bytes.as_slice()) && face.bytes() != blob.bytes.as_slice()) {
                *owner = None;
            }
            owner.clone()
        };
        if let Some(cached) = cached
            && let Some(face) = self.read_file_faces().by_id.get(&cached.id()).and_then(std::sync::Weak::upgrade)
            && std::ptr::eq::<dyn vectorcraft_doc::FileFontFace>(face.as_ref(), cached.as_ref())
        {
            return Some(face);
        }
        let face = self.admit_file_font(blob, limit)?;
        // No registry lock is held here; only resource owners, never weak bindings, keep slots.
        *blob.file_font.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(face.clone());
        Some(face)
    }

    fn admit_file_font(&self, blob: &vectorcraft_doc::ImageBlob, limit: usize) -> Option<Arc<FontFace>> {
        let allocation = Arc::as_ptr(&blob.bytes) as usize;
        if let Some(face) = self.read_file_faces().by_blob.get(&allocation).and_then(std::sync::Weak::upgrade) {
            return Some(face);
        }
        let key = blob.content_key();
        let mut faces = self.file_faces.write().unwrap_or_else(|e| e.into_inner());
        if let Some(face) = faces
            .by_key
            .get(&key)
            .and_then(|bucket| bucket.iter().filter_map(std::sync::Weak::upgrade).find(|face| face.data() == blob.bytes.as_slice()))
        {
            return Some(face);
        }
        // Reap on admission, including dead hash buckets, so closed documents recover allowance.
        faces.by_id.retain(|_, face| face.strong_count() != 0);
        faces.by_blob.retain(|_, face| face.strong_count() != 0);
        faces.by_key.retain(|_, bucket| {
            bucket.retain(|face| face.strong_count() != 0);
            !bucket.is_empty()
        });
        if faces.by_id.len() >= limit {
            return None;
        }
        let (i, spec) = super::scan::enumerate_faces(&blob.bytes).into_iter().next()?;
        let mut face = super::build::make_face(super::face::FontBytes::Owned(blob.bytes.clone()), i, spec, None)?;
        face.programs = craft::font_instructions::FontPrograms::default().into();
        face.partial = true;
        let face = Arc::new(face);
        faces.by_id.insert(face.id, Arc::downgrade(&face));
        faces.by_blob.insert(allocation, Arc::downgrade(&face));
        faces.by_key.entry(key).or_default().push(Arc::downgrade(&face));
        self.generation.fetch_add(1, super::Ordering::Relaxed);
        Some(face)
    }

    /// Bind only references whose owning document actually carries the bytes. A serialized
    /// reference without its blob cannot borrow a font another document loaded.
    /// Keep owned fallbacks bound even while an installed exact face wins, in case it is removed.
    /// The return value says whether every active reference was admitted.
    pub fn bind_file_fonts<'a>(&self, t: &mut vectorcraft_doc::TextObject, image: impl Fn(&str) -> Option<&'a vectorcraft_doc::ImageBlob>) -> bool {
        let mut resources: Vec<(String, Arc<dyn vectorcraft_doc::FileFontFace>)> = vec![];
        let mut complete = true;
        for font in t.file_fonts_in_use() {
            if !t.runs.iter().any(|r| r.style.font_family == font.family && r.style.font_style == font.style)
                || resources.iter().any(|(key, _)| *key == font.key)
            {
                continue;
            }
            let face = image(&font.key).and_then(|blob| self.keep_file_font(blob));
            if let Some(face) = face {
                resources.push((font.key.clone(), face));
            } else {
                complete = false;
            }
        }
        if let Some(fonts) = t.file_fonts.as_mut()
            && fonts.bind(resources)
        {
            t.cached_bounds = None;
            t.cached_baselines.clear();
            self.generation.fetch_add(1, super::Ordering::Relaxed);
        }
        complete
    }

    /// Bind text throughout a resource tree, including opacity masks, reporting rejected fonts. `masks` holds
    /// the masks bound so far: trees bound with one value go on sharing the masks they share.
    pub fn bind_node_file_fonts<'a>(
        &self,
        n: &mut vectorcraft_doc::Node,
        image: &impl Fn(&str) -> Option<&'a vectorcraft_doc::ImageBlob>,
        masks: &mut vectorcraft_doc::ChangedMasks,
    ) -> Vec<String> {
        self.bind_searched_file_fonts(n, image, masks, &mut vectorcraft_doc::ChangedMasks::default())
    }

    /// [`Self::bind_node_file_fonts`] with the masks that [`has_file_fonts`] searched so far.
    fn bind_searched_file_fonts<'a>(
        &self,
        n: &mut vectorcraft_doc::Node,
        image: &impl Fn(&str) -> Option<&'a vectorcraft_doc::ImageBlob>,
        masks: &mut vectorcraft_doc::ChangedMasks,
        searched: &mut vectorcraft_doc::ChangedMasks,
    ) -> Vec<String> {
        fn visit<'a>(
            db: &FontDb,
            n: &mut vectorcraft_doc::Node,
            image: &impl Fn(&str) -> Option<&'a vectorcraft_doc::ImageBlob>,
            masks: &mut vectorcraft_doc::ChangedMasks,
            searched: &mut vectorcraft_doc::ChangedMasks,
            warnings: &mut Vec<String>,
        ) {
            if let vectorcraft_doc::NodeKind::Text(t) = &mut n.kind
                && !db.bind_file_fonts(t, image)
            {
                for font in t.file_fonts_in_use() {
                    if t.runs.iter().any(|r| r.style.font_family == font.family && r.style.font_style == font.style)
                        && t.file_fonts.as_ref().is_none_or(|fonts| fonts.face(&font.key).is_none())
                        && !db.overrides_file_font(&font.family, &font.style)
                    {
                        let note = format!(
                            "the file font {} {} could not be used (missing, invalid or live-font limit reached); its text uses a substitute",
                            font.family, font.style
                        );
                        if !warnings.contains(&note) {
                            warnings.push(note);
                        }
                    }
                }
            }
            if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
                && let Some(art) = masks.changed(&mask.art, |art, masks| {
                    has_file_fonts(art, searched).then(|| {
                        let mut art = Arc::clone(art);
                        visit(db, Arc::make_mut(&mut art), image, masks, searched, warnings);
                        art
                    })
                })
            {
                mask.art = art;
            }
            for child in n.children_mut().into_iter().flatten() {
                if has_file_fonts(child, searched) {
                    visit(db, Arc::make_mut(child), image, masks, searched, warnings);
                }
            }
        }
        let mut warnings = vec![];
        visit(self, n, image, masks, searched, &mut warnings);
        warnings
    }

    /// Establish document ownership before layout; unrelated blobs never enter the font cache.
    pub fn bind_document_file_fonts(&self, doc: &mut vectorcraft_doc::Document) -> Vec<String> {
        let vectorcraft_doc::Document { layers, symbols, graph_designs, patterns, pattern_edit, images, .. } = doc;
        let trees = layers.iter_mut().chain(symbols.iter_mut().map(|s| &mut s.art)).chain(graph_designs.iter_mut().map(|g| &mut g.art));
        let patterns = patterns.iter_mut().chain(pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()));
        let mut warnings = vec![];
        let (mut masks, mut searched) = (vectorcraft_doc::ChangedMasks::default(), vectorcraft_doc::ChangedMasks::default());
        for root in trees.chain(patterns.flat_map(|p| &mut p.art)) {
            if !has_file_fonts(root, &mut searched) {
                continue;
            }
            for note in self.bind_searched_file_fonts(Arc::make_mut(root), &|key| images.get(key), &mut masks, &mut searched) {
                if !warnings.contains(&note) {
                    warnings.push(note);
                }
            }
        }
        warnings
    }

    /// Is `id` a live file-font resource?
    pub fn is_file_font(&self, id: u32) -> bool {
        self.read_file_faces().by_id.get(&id).is_some_and(|face| face.strong_count() != 0)
    }

    pub(super) fn read_file_faces(&self) -> std::sync::RwLockReadGuard<'_, super::FileFaces> {
        self.file_faces.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a loaded or installed exact match takes precedence over an embedded face.
    pub fn overrides_file_font(&self, family: &str, style: &str) -> bool {
        self.resolve(family, style).is_some_and(|(face, matched)| matched == FontMatch::Exact && !self.is_document_face(face.id()))
    }

    /// For each run of `t`, the font a file carried that draws it ([`vectorcraft_doc::FileFonts`]).
    /// The font must be bound to its owning blob and the run must lack a loaded or installed exact
    /// match. Returns `None` for runs drawn in another font, or an empty vector if none use a file font.
    pub fn file_faces(&self, t: &vectorcraft_doc::TextObject) -> Vec<Option<Arc<FontFace>>> {
        if t.file_fonts.is_none() {
            return vec![];
        }
        let fonts = t.file_fonts_in_use();
        if fonts.is_empty() {
            return vec![];
        }
        // Each family and style's answer once: a line has a run per character it spaces apart.
        let mut known: Vec<(&str, &str, Option<Arc<FontFace>>)> = vec![];
        let mut out = Vec::with_capacity(t.runs.len());
        for r in &t.runs {
            let (family, style) = (r.style.font_family.as_str(), r.style.font_style.as_str());
            let face = match known.iter().find(|(f, s, _)| *f == family && *s == style) {
                Some((.., face)) => face.clone(),
                None => {
                    let face = fonts
                        .iter()
                        .find(|f| f.family == family && f.style == style)
                        .filter(|_| !self.overrides_file_font(family, style))
                        .and_then(|f| t.file_fonts.as_ref()?.face(&f.key))
                        .and_then(|face| self.read_file_faces().by_id.get(&face.id()).and_then(std::sync::Weak::upgrade));
                    known.push((family, style, face.clone()));
                    face
                }
            };
            out.push(face);
        }
        if out.iter().all(Option::is_none) { vec![] } else { out }
    }
}

#[cfg(test)]
#[path = "file_fonts_tests.rs"]
mod file_fonts_tests;
#[cfg(test)]
mod nearest_face_tests {
    use super::*;

    /// An installed family whose condensed face is named Book and whose normal-width face is Light:
    /// Regular is drawn in the Light, and asking again doesn't read the family's files again.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_family_whose_nearest_face_is_loaded_is_not_read_again() {
        use crate::tests::regular_style::{FAMILY, face, light};
        let dir = std::env::temp_dir().join(format!("vc-nearest-loaded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let condensed_book = face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans Book"), (6, "WidthtestSans-Book")], 400, 4);
        std::fs::write(dir.join("WidthtestSans-Book.ttf"), condensed_book).unwrap();
        std::fs::write(dir.join("WidthtestSans-Light.ttf"), light()).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let reads = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = reads.clone();
        super::super::traits::on_file_stamped(Some(Box::new(move |_: &std::path::Path| counted.set(counted.get() + 1))));
        let styles: Vec<String> = (0..3).filter_map(|_| db.face(FAMILY, "Regular")).map(|f| f.style.clone()).collect();
        super::super::traits::on_file_stamped(None);
        assert_eq!(styles, ["Light", "Light", "Light"]);
        assert_eq!(reads.get(), 2, "each of the family's two files is read once");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The nearer face's file can't be read at the first lookup: the family isn't recorded as
    /// read, and the next lookup reads the file and draws the face.
    #[cfg(unix)]
    #[test]
    fn a_nearer_face_that_could_not_be_read_is_read_at_the_next_lookup() {
        use crate::tests::regular_style::{FAMILY, face};
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("vc-nearest-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("WidthtestSans-Regular.ttf");
        std::fs::write(&file, face(&[(1, FAMILY), (2, "Regular"), (4, FAMILY), (6, "WidthtestSans-Regular")], 400, 5)).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let condensed_book = face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans Book"), (6, "WidthtestSans-Book")], 400, 4);
        assert_eq!(db.add_font(condensed_book), 1);
        let opened = lock_once_stamped(&file);
        let first = db.face(FAMILY, "").map(|f| f.style.clone());
        super::super::traits::on_file_stamped(None);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(opened.get().is_some(), "the lookup read the file");
        if opened.get() == Some(true) {
            // A process that may read any file (root) opened it: nothing to check.
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        assert_eq!(first.as_deref(), Some("Book"), "the stand-in, while the file can't be read");
        assert_eq!(db.face(FAMILY, "").map(|f| f.style.clone()).as_deref(), Some("Regular"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Make `file` unreadable (mode 000) once a lookup takes its stamp, which leaves its size and
    /// time as they were. The cell says whether that happened, and whether the file could still be
    /// opened then (as root).
    #[cfg(unix)]
    fn lock_once_stamped(file: &std::path::Path) -> std::rc::Rc<std::cell::Cell<Option<bool>>> {
        use std::os::unix::fs::PermissionsExt;
        let opened = std::rc::Rc::new(std::cell::Cell::new(None));
        let (locked, seen) = (file.to_path_buf(), opened.clone());
        super::super::traits::on_file_stamped(Some(Box::new(move |p: &std::path::Path| {
            if p == locked.as_path() {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap();
                seen.set(Some(std::fs::File::open(p).is_ok()));
            }
        })));
        opened
    }

    /// The record covers every style of the family: a lookup that loads the nearer Regular while
    /// the Bold file can't be read doesn't keep a later Semibold lookup from reading the Bold.
    #[cfg(unix)]
    #[test]
    fn a_face_of_another_style_that_could_not_be_read_is_read_for_its_style() {
        use crate::tests::regular_style::{FAMILY, bold, face};
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("vc-nearest-unread-bold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("WidthtestSans-Regular.ttf"),
            face(&[(1, FAMILY), (2, "Regular"), (4, FAMILY), (6, "WidthtestSans-Regular")], 400, 5),
        )
        .unwrap();
        let bold_file = dir.join("WidthtestSans-Bold.ttf");
        std::fs::write(&bold_file, bold()).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let condensed_book = face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans Book"), (6, "WidthtestSans-Book")], 400, 4);
        assert_eq!(db.add_font(condensed_book), 1);
        let opened = lock_once_stamped(&bold_file);
        let first = db.face(FAMILY, "").map(|f| f.style.clone());
        super::super::traits::on_file_stamped(None);
        std::fs::set_permissions(&bold_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(opened.get().is_some(), "the lookup read the file");
        if opened.get() == Some(true) {
            // A process that may read any file (root) opened it: nothing to check.
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        assert_eq!(first.as_deref(), Some("Regular"), "the nearer face loaded while the Bold file couldn't be read");
        assert_eq!(db.face(FAMILY, "Semibold").map(|f| f.style.clone()).as_deref(), Some("Bold"));
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod shared_outline_tests {
    use super::super::glyph_pen::FlipPen;
    use super::*;
    use skrifa::instance::Size;
    use skrifa::outline::DrawSettings;
    use skrifa::{GlyphId, MetadataProvider};

    /// A variable font kept from a file, whose license allows only the whole font, may not be embedded
    /// at other axis settings either: it still has only the glyphs its file shows.
    #[test]
    fn an_instance_of_a_kept_font_keeps_its_embedding_permission() {
        use crate::embed::Embedding;
        let bytes = crate::test_fonts::variable_font().and_then(|font| crate::test_fonts::with_fs_type(font, 0x0100)).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        assert!(db.add_font(bytes.clone()) > 0);
        let loaded = db.face(crate::test_fonts::VARIABLE_FAMILY, "Bold").unwrap();
        let kept = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes)).unwrap();
        let axes = std::collections::BTreeMap::from([("wght".to_string(), 550.0)]);
        for (face, allowed) in [(kept, Embedding::Forbidden), (loaded, Embedding::Whole)] {
            let instance = db.instance(&face, &axes);
            assert_ne!(instance.id(), face.id());
            assert_eq!([face.embedding(), instance.embedding()], [allowed; 2]);
        }
    }

    #[test]
    fn shared_outlines_match_original_pen_for_variable_instances() {
        let db = FontDb::with_font_dirs(vec![]);
        let bytes = crate::test_fonts::variable_font().expect("the test font is built from a bundled one");
        assert!(db.add_font(bytes) > 0);
        let face = db.face(crate::test_fonts::VARIABLE_FAMILY, "Bold").expect("named instance is registered");
        let f = face.skrifa().expect("font parses");
        for ch in ['A', 'V', ' ', 'a'] {
            let Some(glyph) = f.charmap().map(ch) else { continue };
            let mut old = FlipPen(BezPath::new());
            if let Some(outline) = f.outline_glyphs().get(GlyphId::new(glyph.to_u32())) {
                // Match the prior production behavior, including a partial path on error.
                let _ = outline.draw(DrawSettings::unhinted(Size::unscaled(), face.location()), &mut old);
            }
            assert_eq!(*db.outline(&face, glyph.to_u32()), old.0, "glyph {ch}");
        }
    }

    // Generated CFF keeps the differential tests independent of installed fonts.
    fn cff_font(program: &[u8]) -> Vec<u8> {
        let mut cff = vec![1, 0, 4, 4, 0, 1, 1, 1, 2, b'X', 0, 1, 1, 1, 7, 29, 0, 0, 0, 25, 17, 0, 0, 0, 0];
        cff.extend_from_slice(&[0, 1, 4]);
        cff.extend_from_slice(&1u32.to_be_bytes());
        cff.extend_from_slice(&((program.len() as u32) + 1).to_be_bytes());
        cff.extend_from_slice(program);
        let mut builder = write_fonts::FontBuilder::new();
        let mut head = vec![0; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut hhea = vec![0; 36];
        hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
        for (tag, data) in [(b"head", head), (b"hhea", hhea), (b"hmtx", vec![0, 100, 0, 0]), (b"maxp", vec![0, 0, 0x50, 0, 0, 1]), (b"CFF ", cff)] {
            builder.add_raw(write_fonts::types::Tag::new(tag), data);
        }
        builder.build()
    }

    #[test]
    fn malformed_cff_prefix_matches_original_pen() {
        let bytes = cff_font(&[139, 139, 21, 239, 139, 5, 10, 14]);
        let gid = 0;
        let f = skrifa::FontRef::new(&bytes).unwrap();
        let mut old = FlipPen(BezPath::new());
        let result = f
            .outline_glyphs()
            .get(GlyphId::new(gid))
            .unwrap()
            .draw(DrawSettings::unhinted(Size::unscaled(), skrifa::instance::LocationRef::default()), &mut old);
        assert!(result.is_err());
        assert!(!old.0.elements().is_empty());
        let shared = FaceOutlines::new(f, skrifa::instance::Location::default());
        let mut streamed = FlipPen(BezPath::new());
        assert!(shared.draw(GlyphId::new(gid), &mut streamed).unwrap().is_err());
        assert_eq!(streamed.0, old.0);
    }

    #[test]
    fn large_valid_outline_matches_original_pen() {
        let mut program = vec![139, 139, 21];
        for _ in 0..100_001 {
            program.extend_from_slice(&[140, 6]);
        }
        program.push(14);
        let bytes = cff_font(&program);
        let f = skrifa::FontRef::new(&bytes).unwrap();
        let mut old = FlipPen(BezPath::new());
        f.outline_glyphs()
            .get(GlyphId::new(0))
            .unwrap()
            .draw(DrawSettings::unhinted(Size::unscaled(), skrifa::instance::LocationRef::default()), &mut old)
            .unwrap();
        assert!(old.0.elements().len() > 100_000);
        let shared = FaceOutlines::new(f, skrifa::instance::Location::default());
        let mut streamed = FlipPen(BezPath::new());
        shared.draw(GlyphId::new(0), &mut streamed).unwrap().unwrap();
        assert_eq!(streamed.0, old.0);
    }
}
