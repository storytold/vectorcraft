use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft::ui::contract::{Entry, MemoKey, MemoProps, Show as _};
use craft::ui::display::Divider;
use craft::ui::patterns::presets::PresetRow;
use craft::ui::primitives::ContentPainterCx;
use egui::{Rect, Ui};
use serde_json::{Value, json};
use vectorcraft_color::libraries::{BuiltinLibrary, GRADIENT_LIBRARIES, SWATCH_LIBRARIES};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint, Swatch, SwatchLibrary};
use vectorcraft_doc::{Document, inks};
use vectorcraft_engine::cmd::patternlib::{CATEGORY as PATTERN_CATEGORY, PATTERN_LIBRARIES};
use vectorcraft_engine::cmd::swatchlib::{self, LabSpots};

use super::actions::deletable;
use super::library_panel::{self, LibraryKey, LibraryKind, LibraryRef, Row};
use super::{describe, item, kind_icons, paint_swatch, selected};
use crate::VectorcraftApp;
use crate::menus::{Node, Sep, c, cp, sub};
use crate::panels::memo::Memo;

fn library_refs(libs: Vec<swatchlib::LibraryInfo>) -> Vec<LibraryRef> {
    libs.into_iter().map(|l| LibraryRef { submenu: library_panel::submenu(l.category), id: l.id, name: l.name }).collect()
}

/// The swatch libraries with solid colours, for Limit to Library.
pub(crate) fn colour_libraries(app: &VectorcraftApp) -> Vec<LibraryRef> {
    let has_colours = |id: &str| swatchlib::library(&app.session, id).is_some_and(|(_, lib)| lib.iter().any(|w| w.paint.color().is_some()));
    // Built-in gradient and pattern libraries cannot supply solid colours. Do not materialize them.
    library_refs(
        swatchlib::libraries(&app.session)
            .into_iter()
            .filter(|l| !matches!(l.category, "gradients" | PATTERN_CATEGORY) && has_colours(&l.id))
            .collect(),
    )
}

/// The library choices of a `Select`: the document's swatches, a separator, the colour libraries at
/// the top level of the library menu, then each submenu's libraries under its heading.
pub(crate) fn library_entries(app: &VectorcraftApp) -> Vec<Entry<String>> {
    let libs = colour_libraries(app);
    let entry = |l: &LibraryRef| Entry::new(l.id.clone(), library_panel::library_name(&l.id, &l.name).to_string());
    let mut entries = vec![Entry::new(swatchlib::DOCUMENT_SWATCHES.to_string(), tl!(DOCUMENT_SWATCHES)), Entry::separator()];
    entries.extend(libs.iter().filter(|l| l.submenu.is_none()).map(entry));
    let mut submenus: Vec<&'static str> = Vec::new();
    for submenu in libs.iter().filter_map(|l| l.submenu) {
        if !submenus.contains(&submenu) {
            submenus.push(submenu);
        }
    }
    for submenu in submenus {
        entries.push(Entry::heading(tl!(submenu)));
        entries.extend(libs.iter().filter(|l| l.submenu == Some(submenu)).map(entry));
    }
    entries
}

/// What Limit to Library menus call the document's own swatches ([`swatchlib::DOCUMENT_SWATCHES`]).
pub(crate) const DOCUMENT_SWATCHES: &str = "Document Swatches";

/// The name of Limit to Library choice `key` (a library id or [`swatchlib::DOCUMENT_SWATCHES`]);
/// `None` for no limit or a library that is gone.
pub(crate) fn limit_name(app: &VectorcraftApp, key: &str) -> Option<String> {
    match key {
        "" => None,
        swatchlib::DOCUMENT_SWATCHES => Some(DOCUMENT_SWATCHES.into()),
        _ => swatchlib::library(&app.session, key).map(|(info, _)| info.name),
    }
}

/// The Limit to Library key for `l`: a library's id (from its id or name), or
/// [`swatchlib::DOCUMENT_SWATCHES`] as it is.
pub(crate) fn limit_key(app: &VectorcraftApp, l: &str) -> Result<String, String> {
    if l == swatchlib::DOCUMENT_SWATCHES {
        return Ok(l.into());
    }
    swatchlib::library(&app.session, l).map(|(info, _)| info.id).ok_or_else(|| format!("no swatch library `{l}` (see swatch.library.list)"))
}

/// Swatch libraries in library panels (engine: `swatch.library.*`).
pub(crate) struct SwatchLibraries;

#[cfg(test)]
thread_local! {
    static PREPARED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl SwatchLibraries {
    pub(crate) fn prepared_rows() -> usize {
        PREPARED_ROWS.with(std::cell::Cell::get)
    }
}

/// What a library's tiles read besides its swatches.
#[derive(MemoProps)]
pub(crate) struct TileInputs {
    /// Whether the active document, which a click adds the swatch to, is in CMYK color mode.
    cmyk: bool,
    /// The color settings and profiles in use, which decide how the swatches' colors show.
    colors: u64,
    /// The documents the pattern swatches draw from, by swatch name.
    patterns: PatternSources,
    /// The swatches the gradient swatches link to, whose spot inks print over each other.
    inks: LinkedInks,
    /// The Lab spot colors the tints and gradients link to, and how the active document shows them.
    labs: LabInks,
}

/// The Lab spot colors of a library as the active document's Spot Colors option shows them.
struct LabInks {
    /// Those the library's tints and gradients link to.
    linked: LabSpots,
    /// Whether the document shows Lab spot colors in Lab values, not CMYK values; `None` without a document.
    lab_values: Option<bool>,
}

impl LabInks {
    /// `w`'s paint in the colors it has in the document once it is added; `None` when it has them.
    fn shown(&self, w: &Swatch) -> Option<Paint> {
        match w.paint {
            Paint::Solid { color: color @ Color::Lab { .. }, swatch: None, .. } if self.lab_values == Some(false) && w.spot => {
                Some(Paint::solid(Document::cmyk_ink(color)))
            }
            _ => self.linked.shown(&w.paint),
        }
    }
}

/// By the names and Lab colors, as `Debug` writes them, and the option.
impl MemoProps for LabInks {
    fn key(&self, key: &mut MemoKey) {
        format!("{:?}", self.linked).key(key);
        self.lab_values.key(key);
    }
}

/// The swatches that a library's gradients between two swatches link to, by the name the library gives them: the name
/// each has in the active document once the gradient is added, and its color when it is a spot ink.
struct LinkedInks(BTreeMap<String, (String, Option<Color>)>);

impl LinkedInks {
    /// The swatches that `gradients`, swatches of `lib`, link to: a name is the library's first swatch of it when that
    /// is a global or spot color, else the first one of `doc`, the active document, as `swatch.library.add` links them.
    /// The library's own color goes by the name it gets in `doc` ([`swatchlib::LinkNames`]). A spot color named like a
    /// process plate there prints on that plate and is no ink of its own.
    fn of<'a>(doc: Option<&Document>, lib: &'a SwatchLibrary, gradients: impl Iterator<Item = &'a Gradient>) -> Self {
        let mut names: HashSet<&str> = gradients.flat_map(|g| g.stops.iter().filter_map(|s| s.swatch.as_deref())).collect();
        if names.is_empty() {
            return Self(BTreeMap::new());
        }
        let first = lib.iter().filter(|w| names.remove(w.name.as_str())).collect::<Vec<_>>();
        let (own, process): (Vec<_>, Vec<_>) = first.into_iter().partition(|w| w.global || w.spot);
        names.extend(process.iter().map(|w| w.name.as_str()));
        let others = doc.into_iter().flat_map(|d| d.swatches_iter()).filter(|w| names.remove(w.name.as_str()));
        let link_names = doc.filter(|_| !own.is_empty()).map(|d| swatchlib::LinkNames::new(d, lib, &own));
        let own = own.into_iter().map(|w| {
            let name = link_names.as_ref().map_or_else(|| w.name.clone(), |names| names.name_of(w));
            (w.name.clone(), Swatch { name, ..w.clone() })
        });
        let ink = |w: &Swatch| inks::swatch_ink(w).map(|ink| doc.map_or(ink, |d| d.linked_color(ink, true)));
        let links = own.chain(others.map(|w| (w.name.clone(), w.clone())));
        Self(links.map(|(from, w)| (from, (w.name.clone(), ink(&w)))).collect())
    }

    /// `paint` with a gradient's spot inks side by side printed over each other, in CMYK for a document in CMYK color
    /// mode (`cmyk`); `None` when it shows as it is.
    fn shown(&self, paint: &Paint, cmyk: bool) -> Option<Paint> {
        let Paint::Gradient(g) = paint else { return None };
        if self.0.is_empty() || !g.gradient.mixes_inks() {
            return None;
        }
        // Linked by the names in the document, where two names of the library can be one ink.
        let mut linked = g.gradient.clone();
        let mut colors = HashMap::new();
        for link in linked.stops.iter_mut().filter_map(|s| s.swatch.as_mut()) {
            if let Some((name, color)) = self.0.get(link) {
                link.clone_from(name);
                colors.insert(name.as_str(), *color);
            }
        }
        let gradient = inks::SpotInks::among(&linked, cmyk, |name| colors.get(name).copied().flatten())?.mixed(&linked)?;
        Some(Paint::Gradient(Box::new(GradientPaint { gradient, ..(**g).clone() })))
    }
}

/// By every swatch's names and ink color, as `Debug` writes them.
impl MemoProps for LinkedInks {
    fn key(&self, key: &mut MemoKey) {
        format!("{:?}", self.0).key(key);
    }
}

/// The documents a library's pattern swatches draw from, by swatch name, as the active document shows them
/// ([`shown_source`]).
struct PatternSources(HashMap<String, Arc<Document>>);

/// `src`, the document that holds a library's patterns, with their art in the colors that `doc`, the active document,
/// shows it in ([`swatchlib::shown_patterns`]), which are made once for each Spot Colors option and color settings.
fn shown_source(doc: Option<&Document>, src: Arc<Document>) -> Arc<Document> {
    thread_local! {
        static SHOWN: RefCell<Memo<Document, Option<Arc<Document>>>> = RefCell::default();
    }
    let Some(d) = doc.filter(|d| !(d.spot_use_lab && src.spot_use_lab)) else { return src };
    let stamp = crate::panels::color_key() ^ u64::from(d.spot_use_lab);
    let shown = SHOWN.with(|memo| memo.borrow_mut().get(&src, stamp, || swatchlib::shown_patterns(d, &src).map(Arc::new)));
    (*shown).clone().unwrap_or(src)
}

/// Covered by the browser's rows, which name the library, whose pattern documents stay as it loaded them, and by
/// [`TileInputs`]' color settings and Lab spot colors, which [`shown_source`] reads.
impl MemoProps for PatternSources {
    fn key(&self, _: &mut MemoKey) {}
}

impl LibraryKind for SwatchLibraries {
    const KIND: &'static str = "swatches";
    const OPEN: &'static str = "window.swatchLibrary";
    const LIST: &'static str = "swatch.library.list";
    const LOAD: &'static str = "swatch.library.load";
    const COPY: &'static str = "swatch.library.copyToUser";
    const RENAME: &'static str = "swatch.library.rename";
    const DELETE: &'static str = "swatch.library.delete";
    const MANAGE: &'static str = "window.swatchLibrary.manage";
    const MANAGE_TITLE: &'static str = "Manage Swatch Libraries";
    const MENU: &'static str = "Swatch Libraries Menu";
    const ADD: &'static str = "Add to Swatches";
    type Lib = Arc<SwatchLibrary>;
    type Items = SwatchLibrary;
    type Item = Swatch;
    type Thumbs = TileInputs;

    fn list(app: &VectorcraftApp) -> Vec<LibraryRef> {
        library_refs(swatchlib::libraries(&app.session))
    }
    fn get(app: &VectorcraftApp, id: &str) -> Option<(String, Self::Lib)> {
        swatchlib::library(&app.session, id).map(|(info, lib)| (info.name, lib))
    }
    fn find(app: &VectorcraftApp, key: &str) -> Option<(String, String, usize)> {
        swatchlib::library(&app.session, key).map(|(info, lib)| (info.id, info.name, lib.len()))
    }
    fn path(app: &VectorcraftApp, id: &str) -> Option<String> {
        app.session.swatch_libraries.path(id).map(str::to_string)
    }
    fn user(app: &VectorcraftApp) -> &dyn swatchlib::UserLibraries {
        &app.session.swatch_libraries
    }
    fn same(a: &Self::Lib, b: &Self::Lib) -> bool {
        Arc::ptr_eq(a, b)
    }
    /// Ungrouped swatches, then each colour group's folder and swatches, as in the Swatches panel; the browser's Find
    /// narrows them.
    fn rows<'a>(lib: &'a Self::Lib, _id: &str) -> Vec<Row<'a, Swatch>> {
        use library_panel::ItemIndex;
        let row = |w: &'a Swatch, index| Row { name: &w.name, item: Some((w, index)) };
        let mut out: Vec<Row<Swatch>> = lib.swatches.iter().enumerate().map(|(i, w)| row(w, ItemIndex::Flat(i))).collect();
        for (group, g) in lib.groups.iter().enumerate() {
            if !g.swatches.is_empty() {
                out.push(Row { name: &g.name, item: None });
                out.extend(g.swatches.iter().enumerate().map(|(item, w)| row(w, ItemIndex::Grouped { group, item })));
            }
        }
        #[cfg(test)]
        PREPARED_ROWS.with(|rows| rows.set(rows.get() + out.len()));
        out
    }
    fn item_at(items: &Self::Items, index: library_panel::ItemIndex) -> Option<&Self::Item> {
        match index {
            library_panel::ItemIndex::Flat(index) => items.swatches.get(index),
            library_panel::ItemIndex::Grouped { group, item } => items.groups.get(group)?.swatches.get(item),
        }
    }
    fn needs_thumb_context(item: &Self::Item) -> bool {
        match &item.paint {
            Paint::Pattern { .. } => true,
            Paint::Gradient(g) => g.gradient.stops.iter().any(|s| s.swatch.is_some()),
            Paint::Solid { swatch, .. } => swatch.is_some(),
            Paint::None => false,
        }
    }
    /// A built-in library's swatch or color group in the UI language, a numbered one ("Warm Gray
    /// 3") with its number as it is; a User Defined or loaded library's as it is named.
    fn label<'a>(id: &str, name: &'a str) -> Cow<'a, str> {
        let built_in = SWATCH_LIBRARIES.iter().chain(GRADIENT_LIBRARIES).any(|b| b.id == id) || PATTERN_LIBRARIES.iter().any(|b| b.id == id);
        if built_in { crate::i18n::numbered_label(crate::i18n::current(), name) } else { Cow::Borrowed(name) }
    }
    /// The browser's Find matches the shown name or the stored one (`search_name`).
    fn row(id: &str, w: &Swatch, label: &str) -> PresetRow<LibraryKey> {
        let key = LibraryKey { panel: library_panel::panel_id(Self::KIND, id), name: w.name.clone(), folder: false };
        let mut row = PresetRow::item(key, label, 0);
        row.trailing = kind_icons(&w.paint, w.global, w.spot);
        row.tooltip = Some(format!("{label} ({})", describe(&w.paint, w.global, w.spot)));
        row.search_name = Some(w.name.clone());
        row
    }
    fn thumbs(app: &VectorcraftApp, lib: &Self::Lib, context_items: &[library_panel::ItemIndex]) -> TileInputs {
        let items = || context_items.iter().filter_map(|&index| Self::item_at(lib, index));
        let doc = app.session.active().map(|st| &*st.doc);
        let sources = items().filter_map(|w| swatchlib::pattern_source(&app.session, w).map(|src| (w.name.clone(), shown_source(doc, src))));
        let patterns = PatternSources(sources.collect());
        let gradients = items().filter_map(|w| match &w.paint {
            Paint::Gradient(g) if g.gradient.mixes_inks() => Some(&g.gradient),
            _ => None,
        });
        let inks = LinkedInks::of(doc, lib, gradients);
        let linked = doc.map(|d| LabSpots::of(d, lib, items().map(|w| &w.paint))).unwrap_or_default();
        let labs = LabInks { linked, lab_values: doc.map(|d| d.spot_use_lab) };
        TileInputs { cmyk: crate::panels::color::cmyk_document(app), colors: crate::panels::color_key(), patterns, inks, labs }
    }
    /// The swatch's tile as the active document shows its colors; a pattern library's pattern, or a loaded library's,
    /// drawn from the library, and a gradient's spot inks side by side printed over each other.
    fn thumb(inputs: &TileInputs, cx: &ContentPainterCx<'_>, rect: Rect, w: &Swatch) {
        let recolored = inputs.labs.shown(w);
        let own = recolored.as_ref().unwrap_or(&w.paint);
        let shown = inputs.inks.shown(own, inputs.cmyk);
        let paint = shown.as_ref().unwrap_or(own);
        paint_swatch(cx, rect, paint, inputs.cmyk, false, (w.global, w.spot), inputs.patterns.0.get(&w.name));
    }
    fn drags() -> bool {
        true
    }
    fn describe(w: &Swatch) -> String {
        describe(&w.paint, w.global, w.spot)
    }
    /// Adds the swatch and applies it to the active proxy (Alt: the inactive one), as one step. A
    /// color swatch that was applied also becomes the Color Guide's base color.
    fn click(app: &mut VectorcraftApp, ui: &Ui, id: &str, name: &str) {
        let alt = crate::panels::alt_held(ui);
        let apply = if crate::panels::proxy_cmd(app, alt) == "paint.setFill" { "fill" } else { "stroke" };
        let added = app.run("swatch.library.add", json!({"library": id, "names": [name], "apply": apply, "focus": !alt}));
        // The document's swatch that the paint took, under the name it has there.
        let applied = added.as_ref().ok().and_then(|answer| answer["applied"].as_str());
        let color = applied.and_then(|name| app.session.active()?.doc.swatch(name)?.paint.color());
        crate::panels::color_guide::choose_applied_base(app, added.map(drop), color, None);
    }
    fn add(app: &mut VectorcraftApp, id: &str, names: Vec<String>) {
        crate::panels::run_or_report(app, "swatch.library.add", json!({"library": id, "names": names}));
    }
    fn menu_head(app: &mut VectorcraftApp, ui: &mut Ui) {
        if item(ui, tl!("Default Swatches"), app.session.active().is_some(), None) {
            app.run("swatch.resetDefaults", json!({})).ok();
        }
        Divider::horizontal().show(ui);
    }
    fn menu_tail(app: &mut VectorcraftApp, ui: &mut Ui) {
        Divider::horizontal().show(ui);
        // As a command, so its file dialog, shown off the UI thread, loads the library when it
        // answers.
        if item(ui, tl!("Other Library…"), true, None)
            && let Err(e) = app.run("window.swatchLibrary.other", json!({}))
        {
            app.status(e);
        }
        if item(ui, tl!("Save Swatch Library…"), app.session.active().is_some(), None) {
            let names = deletable(app, &selected(app));
            crate::panels::run_or_report(app, "ui.saveSwatchLibrary", json!({ "names": names }));
        }
    }
}

/// `window.swatchLibrary {library}`: open a swatch library in its own panel (`library` null closes
/// every swatch library panel).
pub(crate) fn open_library(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    library_panel::open_command::<SwatchLibraries>(app, p)
}

/// `swatch.library.load` params, then open the library in its panel.
pub(crate) fn load_library(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    library_panel::load_and_open::<SwatchLibraries>(app, params)
}

/// Other Library…: load the library (or document) at `path`, else one picked in an open dialog.
pub(crate) fn other_library(app: &mut VectorcraftApp, path: Option<String>) -> Result<Value, String> {
    library_panel::pick_library_file(app, path, library_panel::library_pick_filters(SwatchLibraries::KIND), load_library)
}

/// The id prefix of the Window → Swatch Libraries → User Defined slots.
pub(crate) const USER_SLOT: &str = "window.userSwatchLibrary";

/// The User Defined library slot `id` (`window.userSwatchLibrary3`) stands for.
pub(crate) fn user_library(app: &VectorcraftApp, id: &str) -> Option<swatchlib::LibraryInfo> {
    library_panel::user_slot(id, USER_SLOT, swatchlib::libraries(&app.session))
}

/// Window → Swatch Libraries.
pub(crate) fn window_menu() -> Vec<Node> {
    const SLOTS: [&str; 10] = [
        "window.userSwatchLibrary1",
        "window.userSwatchLibrary2",
        "window.userSwatchLibrary3",
        "window.userSwatchLibrary4",
        "window.userSwatchLibrary5",
        "window.userSwatchLibrary6",
        "window.userSwatchLibrary7",
        "window.userSwatchLibrary8",
        "window.userSwatchLibrary9",
        "window.userSwatchLibrary10",
    ];
    let open = |b: &'static BuiltinLibrary| cp(b.name, "window.swatchLibrary", json!({ "library": b.id }));
    let patterns = PATTERN_LIBRARIES.iter().map(open_pattern).collect();
    let mut items = vec![c("Default Swatches", "swatch.resetDefaults"), Sep];
    items.extend(SWATCH_LIBRARIES.iter().map(open));
    items.extend([
        sub("Gradients", GRADIENT_LIBRARIES.iter().map(open).collect()),
        sub("Patterns", patterns),
        Sep,
        sub("User Defined", SLOTS.iter().map(|id| c("User Library", id)).collect()),
        Sep,
        c("Other Library…", "window.swatchLibrary.other"),
        c("Save Swatch Library…", "ui.saveSwatchLibrary"),
        c("Manage Libraries…", SwatchLibraries::MANAGE),
    ]);
    items
}

fn open_pattern(b: &vectorcraft_engine::cmd::patternlib::BuiltinPatternLibrary) -> Node {
    cp(b.name, "window.swatchLibrary", json!({ "library": b.id }))
}
