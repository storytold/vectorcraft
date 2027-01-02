//! Brush libraries (Window → Brush Libraries, the Brushes panel's library button): read-only sets
//! of brushes the library panel shows. A library is a document holding the brushes with the
//! resources their art uses (patterns, symbols, swatches, graphic styles, images); saved, it is a
//! native `.vectorcraft` file, which File › Open also opens. The built-in libraries are generated
//! here ([`BUILTIN`]); User Defined ones are the `.vectorcraft` files in the user library folder
//! ([`Libraries`]), and Other Library… loads the brushes of any document VectorCraft opens.
//! `brush.addFromLibrary` copies brushes into the document; `brush.saveLibrary` writes the
//! document's.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_brush::{
    self as brush, ArtBrush, ArtScale, Bristle, BristleShape, Brush, BrushKind, Calligraphic, Colorization, PatternBrush, PatternFit, Scatter,
    Variation,
};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, FillLayer, ImageBlob, ImageObject, Node, NodeId, NodeKind, PatternDef, Symbol};

use super::brushsym::{apply_brush, brush_stroke, brush_targets, roots};
use super::clipboard::Clipboard;
use super::clipboard::resources::{Imported, SwatchChoices};
use super::patterncmds::add_pattern;
use super::swatchlib::recorded_names;
use super::swatchlib::{
    Commands, FileData, LibraryFile, LibraryInfo, concealed_library_id, concealed_library_ids, has_folder, shown_id, shown_library_id, stem,
};
use super::{CommandSpec, Result, Session, always, bad, cmd, has_doc, recorded_switch_or, str_param};

/// The commands for User Defined brush libraries.
const USER: Commands<BrushLibrary> = Commands {
    rename: "brush.renameLibrary",
    delete: "brush.deleteLibrary",
    list: "brush.libraries",
    noun: "brush library",
    of: |s| &mut s.brush_libraries,
    all: libraries,
    find: library,
};

/// The extension of saved brush libraries: native documents.
pub const BRUSHES_EXT: &str = vectorcraft_format::EXTENSION;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "brush.libraries",
            "Brush Libraries",
            [],
            None,
            "{} → {libraries: [{id, name, category: \"builtIn\"|\"user\" (User Defined: the .vectorcraft files in the user library folder, rescanned now)|\"loaded\" (brush.loadLibrary), count, path?}], userFolder} every brush library the library panel opens, in menu order",
            always,
            list
        ),
        cmd!(
            query "brush.library",
            "Brush Library",
            [],
            None,
            "{library: id or name} → {id, name, category, brushes: [{name, type}] (as brush.list)}",
            always,
            get
        ),
        cmd!(
            "brush.addFromLibrary",
            "Add to Brushes",
            ["Window", "Brush Libraries"],
            None,
            "{library: id or name, name? | names?: [brush names in the library] (default: all of it), apply?: false (also apply the first one to paths, as brush.apply does), ids?|id? (the paths apply takes; default the selected ones), swatchConflict? (as edit.paste)} copy library brushes into the document's Brushes as one undo step (with the apply; named Apply Brush when no brush is added and it only applies one), with the resources their art uses (patterns, symbols, swatches, graphic styles, images). A brush the document already has (same name and definition) isn't added again; a name another brush has gets a number (\"Ribbon 2\"). The first one becomes the current brush → {library, names: [each brush's name in the document], added: [names added], existing: [names already there], applied: [ids of the paths it was applied to], warning?: as symbol.addFromLibrary}",
            has_doc,
            add
        ),
        cmd!(
            "brush.saveLibrary",
            "Save Brush Library…",
            ["Window", "Brushes"],
            None,
            "{path?, names?: [brush names] (default: all), name?: library name (default: the document's), user?: false (save into the user library folder, listed under User Defined)} save the document's brushes, with the resources their art uses, as a brush library: a .vectorcraft document holding only them → {path, count, library?: id when saved to the user folder}; without path or user → {dataBase64: the file's bytes, count}",
            has_doc,
            save
        ),
        cmd!(
            "brush.loadLibrary",
            "Other Library…",
            ["Window", "Brush Libraries"],
            None,
            "{path? | data?: file text | dataBase64?, name?: file name (default: the path's)} load the brushes of any document VectorCraft opens (see document.formats; one without brushes of its own has the default ones), a saved brush library included, for the library panel (Window → Brush Libraries lists it until the app quits; a file of the user library folder, or a file with the same bytes as one there, opens as that User Defined library) → {library: id, name, count, warnings: [import notes for the document and brush art, those of what was left out first; path finds the files an SVG, DXF or DWG links to]}",
            always,
            load
        ),
        cmd!(
            "brush.copyLibraryToUser",
            "Copy Brush Library to User Defined",
            ["Window", "Brush Libraries"],
            None,
            "{library: id or name of a loaded library (category \"loaded\", brush.loadLibrary)} copy it, unless its file changed since it was loaded, into the user library folder of the desktop app, whose libraries VectorCraft lists as User Defined every time it starts → {library: the copy's id, name, copied: false when the folder already has the same file, path?}. A .vectorcraft file is copied as it is; the brushes of any other document are written to one. No file is replaced. Not an undo step",
            has_user_folder,
            copy_to_user
        ),
        cmd!(
            "brush.renameLibrary",
            "Rename Brush Library",
            ["Window", "Brush Libraries"],
            None,
            "{library: id or name of a User Defined library, name: its new name (1 to 256 characters, without white space around it; another brush library can't have it, compared without case)} rename a library in the user library folder → {library: its id now, name, renamed: false when it has that name already, path?}. A brush library is named after its file, which gets `-` for characters a file name can't have and never replaces another file. Open panels and settings follow. An error, with the libraries listed again, when the file was changed since it was listed. Not an undo step",
            has_user_folder,
            |s, p| USER.rename(s, p)
        ),
        cmd!(
            "brush.deleteLibrary",
            "Delete Brush Library",
            ["Window", "Brush Libraries"],
            None,
            "{library: id or name of a User Defined library, sha256?: the hexadecimal SHA-256 of the only version of its file to delete} delete a library and its file from the user library folder → {library, name, deleted: false when the file was gone already}. This can't be undone, and runs without asking. Brushes already in documents stay. Built-in and loaded libraries can't be deleted. An error, with the libraries listed again, when the file was changed since it was listed",
            has_user_folder,
            |s, p| USER.delete(s, p)
        ),
    ]
}

/// There is a user library folder for brush libraries (the desktop app sets one).
fn has_user_folder(s: &Session) -> std::result::Result<(), String> {
    has_folder(&s.brush_libraries)
}

fn copy_to_user(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.copyLibraryToUser";
    USER.copy(s, p, C, BRUSHES_EXT, |lib| encoded(lib, C))
}

/// A brush library: its name, its brushes (in panel order) and a document holding them with the
/// resources their art uses; the document has no art of its own.
#[derive(Clone, Debug)]
pub struct BrushLibrary {
    pub name: String,
    pub brushes: Vec<Brush>,
    pub doc: Document,
}

impl Default for BrushLibrary {
    fn default() -> Self {
        Self { name: String::new(), brushes: vec![], doc: Document::new(100.0, 100.0) }
    }
}

impl BrushLibrary {
    pub fn len(&self) -> usize {
        self.brushes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.brushes.is_empty()
    }
    pub fn brush(&self, name: &str) -> Option<&Brush> {
        self.brushes.iter().find(|b| b.name == name)
    }

    /// Document `src`'s brushes `names` (empty: all of them, in panel order) as a library named
    /// `name`: the brushes and every resource their art uses. An error when the library would copy the
    /// opacity masks shared in the art of those resources into too many objects.
    pub fn from_document(src: &Document, names: &[String], name: String) -> std::result::Result<Self, String> {
        let all = brush::library(src);
        // Names looked up in sets: scanning the lists for each brush made a library of N brushes
        // cost N² comparisons.
        let have: HashSet<&str> = all.iter().map(|b| b.name.as_str()).collect();
        if let Some(n) = names.iter().find(|n| !have.contains(n.as_str())) {
            return Err(format!("no brush `{n}`"));
        }
        let wanted: HashSet<&str> = names.iter().map(String::as_str).collect();
        let picked = all.iter().filter(|b| names.is_empty() || wanted.contains(b.name.as_str()));
        let clip = Clipboard::gather(src, picked.map(|b| stroke(&b.name)).collect());
        clip.check_document_masks().map_err(|e| e.to_string())?;
        let mut doc = clip.to_document();
        for l in &mut doc.layers {
            if let Some(ch) = Arc::make_mut(l).children_mut() {
                ch.clear();
            }
        }
        // The brushes picked and those their art paints with, in the panel order of the document
        // they came from.
        let kept: HashSet<&str> = clip.brushes.iter().map(|c| c.name.as_str()).collect();
        let brushes: Vec<Brush> = all.iter().filter(|b| kept.contains(b.name.as_str())).cloned().collect();
        brush::store(&mut doc, &brushes);
        doc.title = name.clone();
        Ok(Self { name, brushes, doc })
    }
}

impl LibraryFile for BrushLibrary {
    const EXTS: &'static [&'static str] = &[BRUSHES_EXT];
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String> {
        let file = vectorcraft_format::load_file(bytes).map_err(|e| e.to_string())?;
        Ok((BrushLibrary::from_document(&file.doc, &[], stem.to_string())?, file.depth_notes))
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// User Defined and loaded brush libraries.
pub type Libraries = super::swatchlib::Libraries<BrushLibrary>;

/// A path stroked with brush `name` (what the resource gathering follows).
fn stroke(name: &str) -> Node {
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    if let Some(st) = ap.stroke_mut() {
        st.brush = Some(name.into());
    }
    let line = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false);
    Node::path(NodeId(0), PathData::single(line), ap)
}

// ---------- built-in libraries ----------

/// A library generated in code.
pub struct BuiltinBrushLibrary {
    pub id: &'static str,
    pub name: &'static str,
    make: fn() -> BrushLibrary,
}

/// The built-in brush libraries, in menu order: original brushes generated in code.
pub const BUILTIN: &[BuiltinBrushLibrary] = &[
    BuiltinBrushLibrary { id: "art-ribbons", name: "Art Ribbons", make: art_ribbons },
    BuiltinBrushLibrary { id: "ink-and-wash", name: "Ink and Wash", make: ink_and_wash },
    BuiltinBrushLibrary { id: "calligraphic-nibs", name: "Calligraphic Nibs", make: calligraphic_nibs },
    BuiltinBrushLibrary { id: "pressure-sensitive", name: "Pressure Sensitive", make: pressure_sensitive },
    BuiltinBrushLibrary { id: "bristle-brushes", name: "Bristle Brushes", make: bristle_brushes },
    BuiltinBrushLibrary { id: "paint", name: "Paint", make: paint },
    BuiltinBrushLibrary { id: "pattern-borders", name: "Pattern Borders", make: pattern_borders },
    BuiltinBrushLibrary { id: "decorative", name: "Decorative", make: decorative },
    BuiltinBrushLibrary { id: "ornamental", name: "Ornamental", make: ornamental },
    BuiltinBrushLibrary { id: "scatter-shapes", name: "Scatter Shapes", make: scatter_shapes },
    BuiltinBrushLibrary { id: "stipple", name: "Stipple", make: stipple },
    BuiltinBrushLibrary { id: "game-trails", name: "Game Trails", make: game_trails },
    BuiltinBrushLibrary { id: "energy-beams", name: "Energy Beams", make: energy_beams },
    BuiltinBrushLibrary { id: "dry-media", name: "Dry Media", make: dry_media },
    BuiltinBrushLibrary { id: "impact-bursts", name: "Impact Bursts", make: impact_bursts },
    BuiltinBrushLibrary { id: "tech-circuit", name: "Tech Circuit", make: tech_circuit },
    BuiltinBrushLibrary { id: "engraving", name: "Engraving", make: engraving },
    BuiltinBrushLibrary { id: "arrows", name: "Arrows", make: arrows },
    BuiltinBrushLibrary { id: "image-brush", name: "Image Brush", make: image_brush },
    BuiltinBrushLibrary { id: "artistic", name: "Artistic Brushes", make: artistic },
    BuiltinBrushLibrary { id: "vector-packs", name: "Vector Packs", make: vector_packs },
];

/// Built-in library `id`, made once.
fn builtin_library(id: &str) -> Option<Arc<BrushLibrary>> {
    static MADE: LazyLock<Vec<Arc<BrushLibrary>>> = LazyLock::new(|| BUILTIN.iter().map(|b| Arc::new((b.make)())).collect());
    BUILTIN.iter().position(|b| b.id == id).and_then(|i| MADE.get(i).cloned())
}

/// Library `name` of `brushes`, `doc` holding the resources their art uses.
fn built(name: &str, mut doc: Document, brushes: Vec<Brush>) -> BrushLibrary {
    brush::store(&mut doc, &brushes);
    doc.title = name.into();
    BrushLibrary { name: name.into(), brushes, doc }
}

fn filled(p: PathData, paint: Paint) -> Node {
    Node::path(NodeId(0), p, Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Default::default() })
}

fn black(p: PathData) -> Node {
    filled(p, Paint::solid(Color::BLACK))
}

fn group(children: Vec<Node>) -> Node {
    Node::group(NodeId(0), children.into_iter().map(Arc::new).collect())
}

fn polygon(pts: &[(f64, f64)]) -> PathData {
    let pts: Vec<Point> = pts.iter().map(|&(x, y)| Point::new(x, y)).collect();
    PathData::single(SubPath::polyline(&pts, true))
}

/// A band along y = `f(x)` for x in 0..`len`, `thick` pt thick, in `n` steps.
fn band(len: f64, thick: f64, n: usize, f: impl Fn(f64) -> f64) -> PathData {
    let xs: Vec<f64> = (0..=n).map(|i| len * i as f64 / n as f64).collect();
    let mut pts: Vec<Point> = xs.iter().map(|&x| Point::new(x, f(x) - thick / 2.0)).collect();
    pts.extend(xs.iter().rev().map(|&x| Point::new(x, f(x) + thick / 2.0)));
    PathData::single(SubPath::polyline(&pts, true))
}

/// An even-odd ring of radii `outer` and `inner` around `c`.
fn ring(c: Point, outer: f64, inner: f64) -> Node {
    let disc = |r: f64| shapes::ellipse(Rect::new(c.x - r, c.y - r, c.x + r, c.y + r));
    let children = [disc(outer), disc(inner)].into_iter().map(|p| Arc::new(Node::path(NodeId(0), p, Appearance::default()))).collect();
    let mut n = Node::new(NodeId(0), NodeKind::Compound { children, rule: FillRule::EvenOdd });
    n.appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))], ..Default::default() }.into();
    n
}

fn art(name: &str, art: Node, colorization: Colorization) -> Brush {
    Brush { name: name.into(), kind: BrushKind::Art(ArtBrush { art, colorization, ..Default::default() }) }
}

/// Artistic: four original vector compositions that stretch along a path and take its color.
fn artistic() -> BrushLibrary {
    let orbit = group(vec![
        black(band(100.0, 1.4, 64, |x| 3.0 * (x * std::f64::consts::TAU / 40.0).sin())),
        black(band(100.0, 1.4, 64, |x| -3.0 * (x * std::f64::consts::TAU / 40.0).sin())),
    ]);
    let mut petals = vec![black(band(100.0, 0.8, 4, |_| 0.0))];
    for i in 0..6 {
        let x = 9.0 + 16.0 * i as f64;
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        petals.push(black(polygon(&[(x - 6.0, 0.0), (x - 2.0, 5.0 * side), (x + 5.0, 7.0 * side), (x + 2.0, 2.0 * side)])));
    }
    let mut lattice = vec![black(band(100.0, 0.9, 4, |_| 0.0))];
    for i in 0..5 {
        let x = 20.0 * i as f64;
        lattice.push(black(polygon(&[(x, -4.0), (x + 1.0, -4.0), (x + 20.0, 4.0), (x + 19.0, 4.0)])));
        lattice.push(black(polygon(&[(x, 4.0), (x + 1.0, 4.0), (x + 20.0, -4.0), (x + 19.0, -4.0)])));
    }
    let mut facets = Vec::new();
    for i in 0..8 {
        let x = 12.5 * i as f64;
        let high = if i % 2 == 0 { 6.0 } else { 3.5 };
        facets.push(black(polygon(&[(x, -high), (x + 11.0, -high / 2.0), (x + 12.5, 0.0), (x + 11.0, high / 2.0), (x, high)])));
    }
    built(
        "Artistic Brushes",
        Document::new(100.0, 100.0),
        vec![
            art("Orbit Lines", orbit, Colorization::Tints),
            art("Petal Garland", group(petals), Colorization::Tints),
            art("Lattice Braid", group(lattice), Colorization::Tints),
            art("Facet Sweep", group(facets), Colorization::Tints),
        ],
    )
}

/// Original fine-line art for an engraving-style brush library.
fn engraving() -> BrushLibrary {
    let lines = |count: usize, width: f64, spacing: f64| {
        group(
            (0..count)
                .map(|i| {
                    let y = (i as f64 - (count - 1) as f64 / 2.0) * spacing;
                    black(shapes::rectangle(Rect::new(0.0, y - width / 2.0, 100.0, y + width / 2.0)))
                })
                .collect(),
        )
    };
    let taper = group(
        (0..5)
            .map(|i| {
                let y = (i as f64 - 2.0) * 2.2;
                black(polygon(&[(0.0, y - 0.35), (80.0, y - 0.35), (100.0, y), (80.0, y + 0.35), (0.0, y + 0.35)]))
            })
            .collect(),
    );
    let broken = group(
        (0..5)
            .flat_map(|row| {
                (0..4).map(move |segment| {
                    let x = segment as f64 * 25.0 + if row % 2 == 0 { 0.0 } else { 8.0 };
                    let y = (row as f64 - 2.0) * 2.2;
                    black(shapes::rectangle(Rect::new(x, y - 0.3, (x + 16.0).min(100.0), y + 0.3)))
                })
            })
            .collect(),
    );
    built(
        "Engraving",
        Document::new(100.0, 100.0),
        vec![
            art("Fine Hatching", lines(5, 0.65, 2.2), Colorization::Tints),
            art("Dense Hatching", lines(9, 0.42, 1.2), Colorization::Tints),
            art("Tapered Hatching", taper, Colorization::Tints),
            art("Broken Hatching", broken, Colorization::Tints),
        ],
    )
}

/// An Arrows brush whose art stretches only between `start` and `end` (fractions of its length).
fn arrow_art(name: &str, art: Node, start: f64, end: f64) -> Brush {
    Brush {
        name: name.into(),
        kind: BrushKind::Art(ArtBrush {
            art,
            scale: ArtScale::BetweenGuides { start, end },
            colorization: Colorization::Tints,
            ..Default::default()
        }),
    }
}

/// Arrows: original art brushes whose stems stretch while their heads keep their proportions.
fn arrows() -> BrushLibrary {
    let shaft = || black(shapes::rectangle(Rect::new(0.0, -1.0, 82.0, 1.0)));
    let head = || black(polygon(&[(76.0, -7.0), (100.0, 0.0), (76.0, 7.0), (82.0, 0.0)]));
    let solid = group(vec![shaft(), head()]);
    let outline = group(vec![shaft(), black(polygon(&[(76.0, -7.0), (100.0, 0.0), (76.0, 7.0), (78.0, 4.0), (91.0, 0.0), (78.0, -4.0)]))]);
    let double = group(vec![
        black(shapes::rectangle(Rect::new(18.0, -1.0, 82.0, 1.0))),
        head(),
        black(polygon(&[(24.0, -7.0), (0.0, 0.0), (24.0, 7.0), (18.0, 0.0)])),
    ]);
    let chevrons = group(vec![shaft(), head(), black(polygon(&[(53.0, -5.0), (66.0, 0.0), (53.0, 5.0), (56.0, 0.0)]))]);
    let dashed = group(
        (0..5)
            .map(|i| {
                let x = f64::from(i) * 16.0;
                black(shapes::rectangle(Rect::new(x, -1.0, x + 10.0, 1.0)))
            })
            .chain(std::iter::once(head()))
            .collect(),
    );
    built(
        "Arrows",
        Document::new(100.0, 100.0),
        vec![
            arrow_art("Solid Arrow", solid, 0.0, 0.76),
            arrow_art("Open Arrow", outline, 0.0, 0.76),
            arrow_art("Double Arrow", double, 0.24, 0.76),
            // The second chevron starts at 53 pt, so only the shaft before it stretches.
            arrow_art("Chevron Arrow", chevrons, 0.0, 0.53),
            arrow_art("Dashed Arrow", dashed, 0.0, 0.76),
        ],
    )
}

/// Art Ribbons: art brushes, 100 pt long, drawn here; Striped Ribbon is filled with the library's
/// own pattern, Pinstripes.
fn art_ribbons() -> BrushLibrary {
    let mut doc = Document::new(100.0, 100.0);
    let stripe = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 6.0, 1.5)), {
        let mut a = Appearance::default();
        a.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::from_hex("#2f80c9").unwrap_or(Color::BLACK)))));
        a
    });
    add_pattern(&mut doc, PatternDef { tile: Rect::new(0.0, 0.0, 6.0, 3.0), ..PatternDef::new("Pinstripes", vec![Arc::new(stripe)]) });
    let notched = polygon(&[(0.0, -3.0), (100.0, -3.0), (95.0, 0.0), (100.0, 3.0), (0.0, 3.0), (5.0, 0.0)]);
    let double = group(vec![black(shapes::rectangle(Rect::new(0.0, -2.5, 100.0, -1.5))), black(shapes::rectangle(Rect::new(0.0, 1.5, 100.0, 2.5)))]);
    let wave = band(100.0, 1.6, 64, |x| 2.5 * (x / 100.0 * 4.0 * std::f64::consts::TAU).sin());
    // Round and thick at the start, tapering to a point.
    let teardrop = {
        let n = 48;
        let half = |x: f64| 3.5 * (1.0 - x / 100.0).powf(0.8) * (x / 4.0).min(1.0).sqrt();
        let xs = |i: usize| 100.0 * i as f64 / n as f64;
        let mut pts: Vec<Point> = (0..=n).map(xs).map(|x| Point::new(x, -half(x))).collect();
        pts.extend((0..n).rev().map(xs).map(|x| Point::new(x, half(x))));
        PathData::single(SubPath::polyline(&pts, true))
    };
    let striped = {
        let mut n =
            filled(shapes::rectangle(Rect::new(0.0, -4.0, 100.0, 4.0)), Paint::Pattern { pattern: "Pinstripes".into(), xf: Default::default() });
        n.appearance.set_stroke(Paint::solid(Color::from_hex("#1d4f7c").unwrap_or(Color::BLACK)));
        n
    };
    let brushes = vec![
        art("Notched Ribbon", black(notched), Colorization::Tints),
        art("Double Line", double, Colorization::Tints),
        art("Wave", black(wave), Colorization::Tints),
        art("Teardrop", black(teardrop), Colorization::Tints),
        art("Striped Ribbon", striped, Colorization::None),
    ];
    built("Art Ribbons", doc, brushes)
}

/// A band between the edges y = `top(x)` and y = `bottom(x)` for x in `from`..`to`, in `n` steps.
fn between(from: f64, to: f64, n: usize, top: impl Fn(f64) -> f64, bottom: impl Fn(f64) -> f64) -> PathData {
    let xs: Vec<f64> = (0..=n).map(|i| from + (to - from) * i as f64 / n as f64).collect();
    let mut pts: Vec<Point> = xs.iter().map(|&x| Point::new(x, top(x))).collect();
    pts.extend(xs.iter().rev().map(|&x| Point::new(x, bottom(x))));
    PathData::single(SubPath::polyline(&pts, true))
}

/// Path `p` filled with gray `hex` at `opacity`: one layer of a wash.
fn wash(p: PathData, hex: &str, opacity: f32) -> Node {
    let mut n = filled(p, Paint::solid(Color::from_hex(hex).unwrap_or(Color::BLACK)));
    n.opacity = opacity;
    n
}

/// How much of a wash's width is left at x: rounded ends, full width from 8 pt in.
fn wash_ends(x: f64) -> f64 {
    let ends = ((x / 8.0).min(1.0) * ((100.0 - x) / 8.0).min(1.0)).max(0.0);
    0.4 + 0.6 * ends.sqrt()
}

/// Ink and Wash: Tapered Ink, broad near its start and thinning to a fine tip; Brush Pen, a
/// rounded nib whose size follows the pen pressure; and two washes of translucent grays, Soft Wash
/// with faint edges and Pooling Wash with a darker rim and two light breaks. Black and grays take
/// the stroke color as tints of it.
fn ink_and_wash() -> BrushLibrary {
    let tapered = {
        let half = |x: f64| 3.0 * (x / 22.0).min(1.0).powf(0.6) * ((100.0 - x) / 78.0).min(1.0).powf(1.4);
        black(between(0.0, 100.0, 48, |x| -0.85 * half(x), |x| 1.15 * half(x)))
    };
    let pen = Brush {
        name: "Brush Pen".into(),
        kind: BrushKind::Calligraphic(Calligraphic {
            angle: 40.0,
            roundness: 75.0,
            size: 5.0,
            variation: [0.0, 0.0, 2.5],
            modes: Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]),
        }),
    };
    let soft = {
        let top = |x: f64| -(4.5 + 0.5 * (x * 0.21).sin() + 0.3 * (x * 0.57 + 1.3).sin()) * wash_ends(x);
        let bottom = |x: f64| (4.5 + 0.45 * (x * 0.26 + 2.1).sin() + 0.3 * (x * 0.69 + 0.4).sin()) * wash_ends(x);
        group(vec![
            wash(between(0.0, 100.0, 40, top, bottom), "#404040", 0.4),
            wash(between(2.0, 98.0, 32, |x| top(x) - 0.7 - 0.3 * (x * 0.43).sin().abs(), |x| top(x) + 0.5), "#404040", 0.2),
            wash(between(3.0, 97.0, 32, |x| bottom(x) - 0.5, |x| bottom(x) + 0.6 + 0.35 * (x * 0.37 + 1.0).sin().abs()), "#404040", 0.18),
            wash(shapes::ellipse(Rect::new(21.0, -2.4, 39.0, 0.8)), "#e6e6e6", 0.22),
            wash(shapes::ellipse(Rect::new(61.0, -0.3, 75.0, 2.3)), "#e6e6e6", 0.18),
        ])
    };
    let pooling = {
        let top = |x: f64| -(4.0 + 0.4 * (x * 0.18 + 0.7).sin() + 0.2 * (x * 0.53).sin()) * wash_ends(x);
        let bottom = |x: f64| (4.0 + 0.35 * (x * 0.23 + 1.9).sin() + 0.25 * (x * 0.61 + 0.2).sin()) * wash_ends(x);
        let rim = |x: f64, k: f64, phase: f64| 0.35 + k * (0.5 + 0.5 * (x * 0.29 + phase).sin());
        group(vec![
            wash(between(0.0, 100.0, 40, top, bottom), "#4d4d4d", 0.35),
            wash(between(1.0, 99.0, 40, top, |x| top(x) + rim(x, 0.45, 0.0)), "#262626", 0.55),
            wash(between(1.0, 99.0, 40, |x| bottom(x) - rim(x, 0.5, 1.1), bottom), "#262626", 0.55),
            wash(polygon(&[(34.0, -2.6), (39.0, -2.8), (36.0, 2.7), (31.0, 2.5)]), "#e6e6e6", 0.2),
            wash(polygon(&[(70.0, -2.4), (74.0, -2.5), (72.0, 2.6), (68.0, 2.4)]), "#e6e6e6", 0.18),
        ])
    };
    let brushes = vec![
        art("Tapered Ink", tapered, Colorization::Tints),
        pen,
        art("Soft Wash", soft, Colorization::Tints),
        art("Pooling Wash", pooling, Colorization::Tints),
    ];
    built("Ink and Wash", Document::new(100.0, 100.0), brushes)
}

fn nib(name: &str, angle: f64, roundness: f64, size: f64) -> Brush {
    Brush { name: name.into(), kind: BrushKind::Calligraphic(Calligraphic { angle, roundness, size, ..Default::default() }) }
}

/// Calligraphic Nibs: pen nibs of several shapes; Pressure Pen's size follows the pen pressure.
fn calligraphic_nibs() -> BrushLibrary {
    let pressure = Brush {
        name: "Pressure Pen".into(),
        kind: BrushKind::Calligraphic(Calligraphic {
            angle: 30.0,
            roundness: 60.0,
            size: 5.0,
            variation: [0.0, 0.0, 4.0],
            modes: Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]),
        }),
    };
    let brushes = vec![
        nib("Fine Nib", 45.0, 25.0, 2.0),
        nib("Broad Nib", 45.0, 15.0, 9.0),
        nib("Chisel", 0.0, 8.0, 6.0),
        nib("Round Pen", 0.0, 100.0, 4.0),
        pressure,
    ];
    built("Calligraphic Nibs", Document::new(100.0, 100.0), brushes)
}

/// A bristle brush: `shape`, then size (pt), bristle length, density, thickness, paint opacity
/// and stiffness (%).
fn bristle(name: &str, shape: BristleShape, [size, length, density, thickness, opacity, stiffness]: [f64; 6]) -> Brush {
    Brush { name: name.into(), kind: BrushKind::Bristle(Bristle { shape, size, length, density, thickness, opacity, stiffness }) }
}

/// Pressure Sensitive: four original marks whose art width or nib size responds to recorded pen
/// pressure. Mouse paths keep the engine's neutral middle-pressure rendering.
fn pressure_sensitive() -> BrushLibrary {
    let flex = black(band(100.0, 5.0, 48, |x| 0.5 * (x / 100.0 * std::f64::consts::TAU).sin()));
    let pulse = group(vec![
        black(band(100.0, 2.8, 64, |x| 1.4 * (x / 100.0 * 2.0 * std::f64::consts::TAU).sin())),
        black(shapes::ellipse(Rect::new(46.0, -2.2, 54.0, 2.2))),
    ]);
    let art_pressure = |name: &str, art: Node, light: f64, heavy: f64| Brush {
        name: name.into(),
        kind: BrushKind::Art(ArtBrush {
            art,
            width: light,
            width_mode: Some(Variation::Pressure),
            width_max: Some(heavy),
            colorization: Colorization::Tints,
            ..Default::default()
        }),
    };
    let nib_pressure = |name: &str, angle: f64, roundness: f64, size: f64, variation: f64| Brush {
        name: name.into(),
        kind: BrushKind::Calligraphic(Calligraphic {
            angle,
            roundness,
            size,
            variation: [0.0, 0.0, variation],
            modes: Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]),
        }),
    };
    built(
        "Pressure Sensitive",
        Document::new(100.0, 100.0),
        vec![
            art_pressure("Flex Ribbon", flex, 35.0, 250.0),
            art_pressure("Pulse Stroke", pulse, 45.0, 280.0),
            nib_pressure("Round Flow", 0.0, 100.0, 7.0, 5.0),
            nib_pressure("Chisel Flow", 35.0, 25.0, 9.0, 7.0),
        ],
    )
}

/// Bristle Brushes: one bristle brush for each tip shape, from a fine liner to wide fans for
/// blending and texture.
fn bristle_brushes() -> BrushLibrary {
    use BristleShape::*;
    let brushes = vec![
        bristle("Fine Liner", RoundPoint, [2.0, 140.0, 30.0, 30.0, 90.0, 75.0]),
        bristle("Pointed Flat", FlatPoint, [5.0, 120.0, 55.0, 35.0, 80.0, 60.0]),
        bristle("Stubby Round", RoundBlunt, [8.0, 60.0, 70.0, 50.0, 85.0, 80.0]),
        bristle("Dry Scrub", FlatBlunt, [10.0, 40.0, 25.0, 60.0, 60.0, 95.0]),
        bristle("Soft Dome", RoundCurve, [12.0, 160.0, 85.0, 20.0, 45.0, 25.0]),
        bristle("Filbert", FlatCurve, [9.0, 110.0, 65.0, 40.0, 70.0, 45.0]),
        bristle("Angled Round", RoundAngle, [7.0, 130.0, 50.0, 35.0, 75.0, 55.0]),
        bristle("Angled Flat", FlatAngle, [11.0, 100.0, 60.0, 45.0, 80.0, 65.0]),
        bristle("Fan Blender", RoundFan, [16.0, 220.0, 40.0, 15.0, 35.0, 20.0]),
        bristle("Grass Fan", FlatFan, [20.0, 260.0, 15.0, 25.0, 65.0, 35.0]),
    ];
    built("Bristle Brushes", Document::new(100.0, 100.0), brushes)
}

fn border(name: &str, side: Node, corner: Option<Node>, fit: PatternFit) -> Brush {
    let kind = BrushKind::Pattern(PatternBrush { side, outer_corner: corner.clone(), inner_corner: corner, fit, ..Default::default() });
    Brush { name: name.into(), kind }
}

/// Tech Circuit: original conductor geometry, drawn as filled paths so widths and chamfers
/// survive brush warping. Pattern tiles meet at x = 0 and 24 with identical lead cross-sections.
fn tech_circuit() -> BrushLibrary {
    let pad = |x: f64| {
        black(polygon(&[
            (x - 4.0, -2.0),
            (x - 2.0, -4.0),
            (x + 2.0, -4.0),
            (x + 4.0, -2.0),
            (x + 4.0, 2.0),
            (x + 2.0, 4.0),
            (x - 2.0, 4.0),
            (x - 4.0, 2.0),
        ]))
    };
    // 45-degree jogs lift the conductor to a parallel run and bring it back.
    let trace = group(vec![
        black(polygon(&[
            (4.0, -1.0),
            (23.0, -1.0),
            (33.0, -11.0),
            (61.0, -11.0),
            (71.0, -1.0),
            (96.0, -1.0),
            (96.0, 1.0),
            (70.0, 1.0),
            (60.0, -9.0),
            (34.0, -9.0),
            (24.0, 1.0),
            (4.0, 1.0),
        ])),
        pad(4.0),
        pad(96.0),
    ]);
    let bus = group([-4.0, 0.0, 4.0].into_iter().map(|y| black(shapes::rectangle(Rect::new(0.0, y - 0.75, 24.0, y + 0.75)))).collect());
    let terminals = group(vec![
        // Overlap the ring's rim without filling the test point's hole.
        black(shapes::rectangle(Rect::new(0.0, -0.6, 15.5, 0.6))),
        black(shapes::rectangle(Rect::new(18.5, -0.6, 24.0, 0.6))),
        pad(6.0),
        ring(Point::new(17.0, 0.0), 3.0, 1.4),
    ]);
    built(
        "Tech Circuit",
        Document::new(100.0, 100.0),
        vec![
            art("Circuit Trace", trace, Colorization::Tints),
            border("Bus Lines", bus, None, PatternFit::Stretch),
            border("Terminal Nodes", terminals, None, PatternFit::Stretch),
        ],
    )
}

/// An invisible rectangle that fixes a tile's width.
fn spacer(r: Rect) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::default())
}

/// Paint: original filled vector art with broad, broken, loaded, and fanned marks. Each is one
/// stroke stretched along the path, with an intentionally different edge and paint distribution.
fn paint() -> BrushLibrary {
    let flat_sweep = group(vec![
        black(band(100.0, 5.0, 64, |x| 0.8 * (x / 100.0 * std::f64::consts::TAU).sin())),
        black(polygon(&[(0.0, -2.5), (7.0, -3.8), (18.0, -2.5)])),
        black(polygon(&[(78.0, 2.5), (94.0, 4.0), (100.0, 2.5)])),
    ]);
    let mut dry_drag = vec![];
    for (y, shift) in [(-5.0, 0.0), (-3.2, 4.0), (-1.3, 1.0), (0.8, 6.0), (2.8, 3.0), (4.8, 8.0)] {
        dry_drag.push(black(shapes::rectangle(Rect::new(2.0 + shift, y, 35.0 + shift, y + 0.8))));
        dry_drag.push(black(shapes::rectangle(Rect::new(40.0 + shift, y, 75.0 - shift / 2.0, y + 0.8))));
        dry_drag.push(black(shapes::rectangle(Rect::new(80.0 - shift / 2.0, y, 98.0, y + 0.8))));
    }
    let mut loaded_stroke = vec![black(band(100.0, 6.0, 64, |x| 1.2 * (x / 100.0 * 2.0 * std::f64::consts::TAU).sin()))];
    for (x, r) in [(12.0, 4.2), (39.0, 3.6), (64.0, 4.8), (88.0, 3.9)] {
        loaded_stroke.push(black(shapes::ellipse(Rect::new(x - r, -r - 1.5, x + r, r + 1.5))));
    }
    let mut fan_sweep = vec![];
    for i in -2..=2 {
        let offset = i as f64;
        fan_sweep.push(black(band(100.0, 1.2, 48, |x| offset * (1.4 + x * 0.045) + 0.3 * (x / 100.0 * std::f64::consts::TAU).sin())));
    }
    let paint_art = |name: &str, art: Node| Brush {
        name: name.into(),
        kind: BrushKind::Art(ArtBrush { art, width: 150.0, colorization: Colorization::Tints, ..Default::default() }),
    };
    built(
        "Paint",
        Document::new(100.0, 100.0),
        vec![
            paint_art("Flat Sweep", flat_sweep),
            paint_art("Dry Drag", group(dry_drag)),
            paint_art("Loaded Stroke", group(loaded_stroke)),
            paint_art("Fan Sweep", group(fan_sweep)),
        ],
    )
}

/// Pattern Borders: pattern brushes of tiles drawn here; Beads has corner tiles.
fn pattern_borders() -> BrushLibrary {
    let zigzag = black(polygon(&[(0.0, 1.4), (5.0, -2.6), (10.0, 1.4), (10.0, 2.6), (5.0, -1.4), (0.0, 2.6)]));
    let beads = group(vec![black(shapes::rectangle(Rect::new(0.0, -0.3, 8.0, 0.3))), black(shapes::ellipse(Rect::new(1.5, -2.5, 6.5, 2.5)))]);
    let dash_dot = group(vec![
        spacer(Rect::new(0.0, -1.0, 12.0, 1.0)),
        black(shapes::rounded_rectangle(Rect::new(0.5, -0.75, 6.5, 0.75), 0.75)),
        black(shapes::ellipse(Rect::new(8.5, -1.0, 10.5, 1.0))),
    ]);
    let scallops = black(band(10.0, 1.0, 20, |x| -3.0 * (x / 10.0 * std::f64::consts::PI).sin()));
    let brushes = vec![
        border("Zigzag", zigzag, None, PatternFit::Stretch),
        border("Beads", beads, Some(ring(Point::ZERO, 3.5, 1.5)), PatternFit::Stretch),
        border("Dash Dot", dash_dot, None, PatternFit::AddSpace),
        border("Scallops", scallops, None, PatternFit::Stretch),
    ];
    built("Pattern Borders", Document::new(100.0, 100.0), brushes)
}

/// Decorative: repeating plant, flower and hanging ornaments drawn as original vector tiles.
/// Every tile joins the next at x = 0 and 48 so open and closed paths stay continuous.
fn decorative() -> BrushLibrary {
    let stem = || black(shapes::rectangle(Rect::new(0.0, -0.65, 48.0, 0.65)));
    let vine = group(vec![
        stem(),
        black(polygon(&[(8.0, -0.2), (12.0, -5.0), (24.0, -8.0), (20.0, -1.0)])),
        black(polygon(&[(28.0, 0.2), (32.0, 5.0), (44.0, 8.0), (40.0, 1.0)])),
    ]);
    let mut blossoms = vec![stem()];
    for x in [12.0, 36.0] {
        for (dx, dy) in [(0.0, -4.0), (4.0, 0.0), (0.0, 4.0), (-4.0, 0.0)] {
            blossoms.push(black(shapes::ellipse(Rect::new(x + dx - 2.5, dy - 2.5, x + dx + 2.5, dy + 2.5))));
        }
        blossoms.push(black(shapes::ellipse(Rect::new(x - 1.3, -1.3, x + 1.3, 1.3))));
    }
    let flowers = group(blossoms);
    let pennants = group(vec![
        black(shapes::rectangle(Rect::new(0.0, -5.2, 48.0, -4.2))),
        black(polygon(&[(4.0, -4.2), (20.0, -4.2), (12.0, 10.0)])),
        black(polygon(&[(28.0, -4.2), (44.0, -4.2), (36.0, 10.0)])),
    ]);
    let lanterns = group(vec![
        black(shapes::rectangle(Rect::new(0.0, -5.0, 48.0, -4.0))),
        black(shapes::rectangle(Rect::new(11.4, -4.0, 12.6, -1.0))),
        black(shapes::ellipse(Rect::new(7.0, -1.0, 17.0, 9.0))),
        black(shapes::rectangle(Rect::new(35.4, -4.0, 36.6, -1.0))),
        black(shapes::ellipse(Rect::new(31.0, -1.0, 41.0, 9.0))),
    ]);
    built(
        "Decorative",
        Document::new(100.0, 100.0),
        vec![
            border("Leaf Vine", vine, None, PatternFit::Stretch),
            border("Blossom Chain", flowers, None, PatternFit::Stretch),
            border("Pennant Garland", pennants, None, PatternFit::Stretch),
            border("Lantern String", lanterns, None, PatternFit::Stretch),
        ],
    )
}

/// Ornamental: one-pass flourishes and arrow accents that stretch with the path rather than
/// repeating a pattern tile. Every shape is original filled vector art.
fn ornamental() -> BrushLibrary {
    let scrollwork = group(vec![
        black(band(100.0, 1.2, 64, |x| 2.6 * (x / 100.0 * std::f64::consts::TAU).sin())),
        ring(Point::new(7.0, 0.0), 4.0, 2.0),
        ring(Point::new(93.0, 0.0), 4.0, 2.0),
        black(polygon(&[(28.0, 1.0), (34.0, -5.0), (40.0, -3.0), (33.0, 2.0)])),
        black(polygon(&[(60.0, 3.0), (66.0, 5.0), (72.0, -1.0), (67.0, -2.0)])),
    ]);
    let arrow = group(vec![
        // The shaft runs into the head's notch at x = 85 so the two overlap.
        black(shapes::rectangle(Rect::new(4.0, -0.7, 86.0, 0.7))),
        black(polygon(&[(80.0, -6.5), (100.0, 0.0), (80.0, 6.5), (85.0, 0.0)])),
        ring(Point::new(7.0, 0.0), 4.0, 1.7),
        black(polygon(&[(25.0, -0.4), (31.0, -4.4), (37.0, -2.0), (31.0, 0.8)])),
        black(polygon(&[(43.0, 0.4), (49.0, 4.4), (55.0, 2.0), (49.0, -0.8)])),
    ]);
    let mut petals = vec![black(band(100.0, 1.0, 48, |x| 1.8 * (x / 100.0 * std::f64::consts::PI).sin()))];
    for x in [19.0, 43.0, 67.0, 87.0] {
        let y = 1.8 * (x / 100.0 * std::f64::consts::PI).sin();
        petals.push(black(shapes::ellipse(Rect::new(x - 4.5, y - 7.5, x + 4.5, y - 0.3))));
        petals.push(black(shapes::ellipse(Rect::new(x - 3.5, y + 0.3, x + 3.5, y + 5.5))));
    }
    let petal_sweep = group(petals);
    let twin_curl = group(vec![
        black(band(100.0, 0.9, 64, |x| -3.8 + 1.6 * (x / 100.0 * 2.0 * std::f64::consts::TAU).sin())),
        black(band(100.0, 0.9, 64, |x| 3.8 - 1.6 * (x / 100.0 * 2.0 * std::f64::consts::TAU).sin())),
        ring(Point::new(8.0, -3.8), 3.0, 1.5),
        ring(Point::new(92.0, 3.8), 3.0, 1.5),
    ]);
    let ornament = |name: &str, art: Node| Brush {
        name: name.into(),
        kind: BrushKind::Art(ArtBrush { art, width: 300.0, colorization: Colorization::Tints, ..Default::default() }),
    };
    built(
        "Ornamental",
        Document::new(100.0, 100.0),
        vec![
            ornament("Scrollwork", scrollwork),
            ornament("Filigree Arrow", arrow),
            ornament("Petal Sweep", petal_sweep),
            ornament("Twin Curl", twin_curl),
        ],
    )
}

fn scatter(name: &str, art: Node, s: Scatter) -> Brush {
    Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..s }) }
}

/// Four original raster stamps. Scatter brushes preserve their image art while placing a copy
/// along the path; art brushes bend their art and cannot bend an image. Each 24 px stamp is placed
/// 6 pt wide, the size of the Scatter Shapes art, so a 1 pt stroke on a 10 pt line shows a stamp.
fn image_brush() -> BrushLibrary {
    const SIDE: u32 = 24;
    const PT_PER_PX: f64 = 0.25;
    let mut doc = Document::new(100.0, 100.0);
    let mut brushes = Vec::new();
    for (index, name) in ["Soft Bloom", "Halftone Field", "Solar Grain", "Color Flecks"].into_iter().enumerate() {
        let mut pixels = Vec::with_capacity((SIDE * SIDE * 4) as usize);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let (dx, dy) = (x as f64 - 11.5, y as f64 - 11.5);
                let r = dx.hypot(dy);
                let angle = dy.atan2(dx);
                let rgba = match index {
                    0 => {
                        let edge = 7.0 + 3.0 * (5.0 * angle).cos();
                        [199, 69, 139, (220.0 * ((edge - r) / 2.5).clamp(0.0, 1.0)) as u8]
                    }
                    1 => {
                        let (gx, gy) = ((x % 6) as f64 - 2.5, (y % 6) as f64 - 2.5);
                        [39, 139, 175, if r < 11.0 && gx.hypot(gy) < 1.9 { 225 } else { 0 }]
                    }
                    2 => {
                        let ray = (9.0 * angle).cos().abs();
                        [234, 144, 40, if r < 3.5 || (r < 10.5 && ray > 0.72) { 235 } else { 0 }]
                    }
                    _ => {
                        let seed = (x * 37 + y * 71 + x * y * 13) % 19;
                        [if seed % 2 == 0 { 67 } else { 114 }, 79, 167, if r < 11.0 && seed < 5 { 210 } else { 0 }]
                    }
                };
                pixels.extend_from_slice(&rgba);
            }
        }
        let Ok(image) =
            craft_image_codecs::Image::from_raw(SIDE, SIDE, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, pixels)
        else {
            continue;
        };
        let Ok(png) = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()) else {
            continue;
        };
        let key = format!("image-brush-{index}");
        doc.images.insert(key.clone(), ImageBlob::png(png));
        let art = Node::new(
            NodeId(0),
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: SIDE,
                height: SIDE,
                xf: Affine::scale(PT_PER_PX) * Affine::translate((-12.0, -12.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        brushes.push(scatter(
            name,
            art,
            Scatter {
                size: (90.0, 110.0),
                spacing: (125.0, 155.0),
                scatter: (-20.0, 20.0),
                rotation: (-15.0, 15.0),
                colorization: Colorization::None,
                ..Default::default()
            },
        ));
    }
    built("Image Brush", doc, brushes)
}

/// Scatter Shapes: scatter brushes of shapes drawn here; Sparkles scatters the library's own
/// symbol, Sparkle.
fn scatter_shapes() -> BrushLibrary {
    let mut doc = Document::new(100.0, 100.0);
    // A four-pointed gold sparkle in the ±10 pt box symbol instances assume.
    let points: Vec<Point> = (0..8)
        .map(|i| {
            let r = if i % 2 == 0 { 10.0 } else { 2.5 };
            let a = std::f64::consts::FRAC_PI_4 * i as f64;
            Point::new(r * a.cos(), r * a.sin())
        })
        .collect();
    let gold = Color::from_hex("#e0a526").unwrap_or(Color::BLACK);
    let sparkle = Node::path(doc.alloc_id(), PathData::single(SubPath::polyline(&points, true)), {
        let mut a = Appearance::default();
        a.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(gold))));
        a
    });
    doc.symbols.push(Symbol { dynamic: false, name: "Sparkle".into(), art: Arc::new(sparkle) });
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Sparkle".into(), xf: Affine::scale(0.3) });
    let random = |a: f64, b: f64| (a, b);
    let base = Scatter { colorization: Colorization::Tints, ..Default::default() };
    let brushes = vec![
        scatter(
            "Stars",
            black(shapes::star(Point::ZERO, 4.0, 1.7, 5, 0.0)),
            Scatter {
                size: random(70.0, 130.0),
                spacing: random(150.0, 220.0),
                scatter: random(-80.0, 80.0),
                rotation: random(-180.0, 180.0),
                ..base.clone()
            },
        ),
        scatter("Rings", ring(Point::ZERO, 2.5, 1.5), Scatter { spacing: (140.0, 140.0), ..base.clone() }),
        scatter(
            "Triangles",
            black(shapes::polygon(Point::ZERO, 3.0, 3, 0.0)),
            Scatter { spacing: (120.0, 120.0), rotation: (90.0, 90.0), rotation_relative_to_path: true, ..base.clone() },
        ),
        scatter(
            "Sparkles",
            instance,
            Scatter {
                size: random(60.0, 140.0),
                spacing: random(110.0, 180.0),
                scatter: random(-60.0, 60.0),
                rotation: random(-45.0, 45.0),
                colorization: Colorization::None,
                ..base
            },
        ),
    ];
    built("Scatter Shapes", doc, brushes)
}

/// Vector Packs: four original, editable vector marks that follow the stroke color.
fn vector_packs() -> BrushLibrary {
    let compass = group(vec![black(shapes::star(Point::ZERO, 10.0, 3.0, 8, 0.0)), black(shapes::ellipse(Rect::new(-1.5, -1.5, 1.5, 1.5)))]);
    let sprig = group(vec![
        black(polygon(&[(-0.7, 10.0), (0.7, 10.0), (0.7, -10.0), (-0.7, -10.0)])),
        black(polygon(&[(0.0, 5.0), (5.0, 2.0), (7.0, -1.0), (3.0, 0.0)])),
        black(polygon(&[(0.0, 0.0), (-5.0, -3.0), (-7.0, -6.0), (-3.0, -5.0)])),
        black(polygon(&[(0.0, -5.0), (5.0, -8.0), (7.0, -10.0), (3.0, -9.0)])),
    ]);
    let diamond = group(vec![
        black(polygon(&[(-9.0, 0.0), (-1.0, -9.0), (-1.0, -1.0)])),
        black(polygon(&[(1.0, -9.0), (9.0, 0.0), (1.0, -1.0)])),
        black(polygon(&[(9.0, 0.0), (1.0, 9.0), (1.0, 1.0)])),
        black(polygon(&[(-1.0, 9.0), (-9.0, 0.0), (-1.0, 1.0)])),
    ]);
    let tide = group(vec![
        black(band(20.0, 1.2, 32, |x| -3.0 + 2.0 * (x * std::f64::consts::TAU / 20.0).sin())),
        black(band(20.0, 1.2, 32, |x| 3.0 + 2.0 * (x * std::f64::consts::TAU / 20.0).sin())),
    ]);
    let settings = Scatter { size: (90.0, 110.0), spacing: (130.0, 160.0), colorization: Colorization::Tints, ..Default::default() };
    built(
        "Vector Packs",
        Document::new(100.0, 100.0),
        vec![
            scatter("Compass Rose", compass, settings.clone()),
            scatter("Botanical Sprig", sprig, settings.clone()),
            scatter("Facet Diamond", diamond, settings.clone()),
            scatter("Tide Crest", tide, settings),
        ],
    )
}

/// Stipple: original dot-based scatter brushes for fine and broad shading along a path.
fn stipple() -> BrushLibrary {
    let dot = |x: f64, y: f64, r: f64, opacity: f32| {
        Node::path(
            NodeId(0),
            shapes::ellipse(Rect::new(x - r, y - r, x + r, y + r)),
            Appearance {
                items: vec![AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(Paint::solid(Color::BLACK)) })],
                ..Default::default()
            },
        )
    };
    let base = Scatter { colorization: Colorization::Tints, ..Default::default() };
    let brushes = vec![
        scatter(
            "Fine Stipple",
            dot(0.0, 0.0, 0.8, 1.0),
            Scatter { size: (70.0, 110.0), spacing: (80.0, 130.0), scatter: (-100.0, 100.0), ..base.clone() },
        ),
        scatter(
            "Dense Stipple",
            group(vec![dot(-1.7, -1.4, 1.0, 1.0), dot(1.5, 0.5, 0.8, 1.0), dot(-0.5, 1.8, 0.65, 1.0)]),
            Scatter { size: (80.0, 120.0), spacing: (55.0, 90.0), scatter: (-70.0, 70.0), ..base.clone() },
        ),
        scatter(
            "Soft Stipple",
            group(vec![dot(-1.2, -0.8, 1.0, 0.45), dot(1.2, 1.1, 0.7, 0.35)]),
            Scatter { size: (55.0, 135.0), spacing: (80.0, 140.0), scatter: (-140.0, 140.0), ..base.clone() },
        ),
        scatter(
            "Bold Stipple",
            group(vec![dot(-1.5, -1.0, 1.8, 1.0), dot(1.6, 1.3, 1.4, 1.0)]),
            Scatter { size: (80.0, 125.0), spacing: (75.0, 115.0), scatter: (-95.0, 95.0), ..base },
        ),
    ];
    built("Stipple", Document::new(100.0, 100.0), brushes)
}

/// Game Trails: art brushes for motion lines and impact streaks (original game HUD / VFX art).
fn game_trails() -> BrushLibrary {
    let speed = {
        let n = 32;
        let half = |x: f64| 2.2 * (1.0 - x / 100.0).powf(1.2).max(0.08);
        let xs = |i: usize| 100.0 * i as f64 / n as f64;
        let mut pts: Vec<Point> = (0..=n).map(xs).map(|x| Point::new(x, -half(x))).collect();
        pts.extend((0..n).rev().map(xs).map(|x| Point::new(x, half(x))));
        PathData::single(SubPath::polyline(&pts, true))
    };
    let dash = group(vec![
        black(shapes::rounded_rectangle(Rect::new(0.0, -1.0, 14.0, 1.0), 1.0)),
        black(shapes::rounded_rectangle(Rect::new(22.0, -1.0, 36.0, 1.0), 1.0)),
        black(shapes::rounded_rectangle(Rect::new(44.0, -1.0, 58.0, 1.0), 1.0)),
        black(shapes::rounded_rectangle(Rect::new(66.0, -1.0, 80.0, 1.0), 1.0)),
        black(shapes::rounded_rectangle(Rect::new(88.0, -1.0, 100.0, 1.0), 1.0)),
    ]);
    let burst = {
        // A wedge that flares from a tip at x=0 to a wide end at x=100.
        let tip = Point::new(0.0, 0.0);
        let top = Point::new(100.0, -6.0);
        let bot = Point::new(100.0, 6.0);
        PathData::single(SubPath::polyline(&[tip, top, bot], true))
    };
    let zigzag = band(100.0, 1.8, 40, |x| {
        let t = (x / 12.5).floor();
        let local = (x / 12.5) - t;
        if (t as i32) % 2 == 0 { -3.0 + 6.0 * local } else { 3.0 - 6.0 * local }
    });
    let brushes = vec![
        art("Speed Line", black(speed), Colorization::Tints),
        art("Dash Trail", dash, Colorization::Tints),
        art("Burst Ray", black(burst), Colorization::Tints),
        art("Zigzag", black(zigzag), Colorization::Tints),
    ];
    built("Game Trails", Document::new(100.0, 100.0), brushes)
}

/// Energy Beams: art brushes for laser, plasma and charge strokes (original game VFX art).
fn energy_beams() -> BrushLibrary {
    let laser = {
        let n = 32;
        let half = |x: f64| 1.6 * (1.0 - (x / 100.0 - 0.5).abs() * 1.6).max(0.12);
        let xs = |i: usize| 100.0 * i as f64 / n as f64;
        let mut pts: Vec<Point> = (0..=n).map(xs).map(|x| Point::new(x, -half(x))).collect();
        pts.extend((0..n).rev().map(xs).map(|x| Point::new(x, half(x))));
        PathData::single(SubPath::polyline(&pts, true))
    };
    let plasma = band(100.0, 2.2, 48, |x| 4.0 * (x / 100.0 * std::f64::consts::PI).sin());
    let charge = band(100.0, 1.6, 56, |x| 3.5 * (x / 100.0 * std::f64::consts::TAU).sin());
    let spark = group(vec![
        black(shapes::rounded_rectangle(Rect::new(0.0, -1.2, 10.0, 1.2), 0.8)),
        black(shapes::rounded_rectangle(Rect::new(18.0, -0.9, 28.0, 0.9), 0.7)),
        black(shapes::rounded_rectangle(Rect::new(36.0, -1.4, 48.0, 1.4), 0.9)),
        black(shapes::rounded_rectangle(Rect::new(56.0, -0.8, 66.0, 0.8), 0.6)),
        black(shapes::rounded_rectangle(Rect::new(74.0, -1.1, 86.0, 1.1), 0.8)),
        black(shapes::rounded_rectangle(Rect::new(92.0, -0.7, 100.0, 0.7), 0.5)),
    ]);
    let brushes = vec![
        art("Laser Bolt", black(laser), Colorization::Tints),
        art("Plasma Arc", black(plasma), Colorization::Tints),
        art("Charge Wave", black(charge), Colorization::Tints),
        art("Spark Trail", spark, Colorization::Tints),
    ];
    built("Energy Beams", Document::new(100.0, 100.0), brushes)
}

/// The fixed-seed number source of the Dry Media grain: integer steps and plain arithmetic, so the
/// art is the same on every run and every platform.
struct Grain(u64);

impl Grain {
    /// The next number in 0..1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    /// The next number in `a`..`b`.
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
}

/// `floor` at x = `x0` and `x1`, rising smoothly to 1 within `ramp` pt of each.
fn ends(x: f64, x0: f64, x1: f64, ramp: f64, floor: f64) -> f64 {
    let t = ((x - x0).min(x1 - x) / ramp).clamp(0.0, 1.0);
    floor + (1.0 - floor) * t * t * (3.0 - 2.0 * t)
}

/// A closed band from x = `x0` to `x1` in `n` steps, at most `half` pt either side of y = 0 times
/// `taper(x)`; each edge point is pulled in by up to `rough` of that.
fn rough_band(g: &mut Grain, (x0, x1): (f64, f64), n: usize, half: f64, rough: f64, taper: impl Fn(f64) -> f64) -> PathData {
    let xs: Vec<f64> = (0..=n).map(|i| x0 + (x1 - x0) * i as f64 / n as f64).collect();
    let mut pts: Vec<Point> = xs.iter().map(|&x| Point::new(x, -half * taper(x) * (1.0 - rough * g.next()))).collect();
    let bottom: Vec<Point> = xs.iter().rev().map(|&x| Point::new(x, half * taper(x) * (1.0 - rough * g.next()))).collect();
    pts.extend(bottom);
    PathData::single(SubPath::polyline(&pts, true))
}

/// A small four-cornered fleck around (`cx`, `cy`), at most `w` × `h` pt either side; one corner
/// in each direction, so its outline never crosses itself.
fn fleck(g: &mut Grain, cx: f64, cy: f64, w: f64, h: f64) -> PathData {
    let mut side = |a: f64, b: f64| g.range(a, b);
    let pts = [
        (cx - w * side(0.6, 1.0), cy + h * side(-0.3, 0.3)),
        (cx + w * side(-0.3, 0.3), cy - h * side(0.6, 1.0)),
        (cx + w * side(0.6, 1.0), cy + h * side(-0.3, 0.3)),
        (cx + w * side(-0.3, 0.3), cy + h * side(0.6, 1.0)),
    ];
    polygon(&pts)
}

/// `body` with `holes` (inside it, apart from each other) cut out, even-odd, in gray `k`: what
/// lies under the stroke shows through the holes.
fn holed(body: PathData, holes: Vec<PathData>, k: f32) -> Node {
    let children = std::iter::once(body).chain(holes).map(|p| Arc::new(Node::path(NodeId(0), p, Appearance::default()))).collect();
    let mut n = Node::new(NodeId(0), NodeKind::Compound { children, rule: FillRule::EvenOdd });
    n.appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::gray(k))))], ..Default::default() }.into();
    n
}

/// Path `p` filled with gray `k` (1 is black).
fn ink(p: PathData, k: f32) -> Node {
    filled(p, Paint::solid(Color::gray(k)))
}

/// Slivers `w` × `h` pt (ranges) in `count` slots along x = 6..94 inside a band `half` pt wide
/// times `taper`. Each stays within `reach` of the band's half width from y = 0, taken where the
/// band is narrowest over the sliver and the 3 pt either side of it, so with `reach` below the
/// band's roughness margin no sliver touches the band's edge or another sliver.
fn slivers(g: &mut Grain, count: usize, half: f64, reach: f64, (w, h): ((f64, f64), (f64, f64)), taper: impl Fn(f64) -> f64) -> Vec<PathData> {
    let slot = 88.0 / count as f64;
    (0..count)
        .map(|i| {
            let cx = 6.0 + slot * (i as f64 + 0.5);
            let (w, h) = (g.range(w.0, w.1), g.range(h.0, h.1));
            let room = reach * half * taper(cx - w - 3.0).min(taper(cx + w + 3.0));
            let cy = g.range(-1.0, 1.0) * (room - h).max(0.0);
            fleck(g, cx, cy, w, h)
        })
        .collect()
}

/// Dry Media: art brushes of grainy dry drawing marks, chalk, pencil, crayon and charcoal (original
/// vector grain from fixed seeds; every brush 100 pt long, black and grays that take the stroke
/// color as tints, gaps cut out so the paper shows).
pub(crate) fn dry_media() -> BrushLibrary {
    // Chalk Grain, 100 × 8 pt: a soft band with narrow scratches and chips along its edges.
    let chalk = {
        let mut g = Grain(0x0c4a_1c0a);
        let taper = |x: f64| ends(x, 0.0, 100.0, 10.0, 0.35);
        let body = rough_band(&mut g, (0.0, 100.0), 36, 4.0, 0.25, taper);
        let scratches = slivers(&mut g, 14, 4.0, 0.7, ((1.2, 2.4), (0.15, 0.3)), taper);
        let mut parts = vec![holed(body, scratches, 0.8)];
        for i in 0..18 {
            let cx = 3.0 + 94.0 * (i as f64 + g.range(0.2, 0.8)) / 18.0;
            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            let cy = side * 4.0 * taper(cx) * g.range(0.7, 0.95);
            let (w, h) = (g.range(0.3, 0.7), g.range(0.25, 0.5));
            let f = fleck(&mut g, cx, cy, w, h);
            parts.push(ink(f, 1.0));
        }
        group(parts)
    };
    // Graphite Pencil, 100 × 2.5 pt: a solid tapered core with fine slanted hatching at its edges.
    let pencil = {
        let mut g = Grain(0x009e_4c11);
        let core = rough_band(&mut g, (0.0, 100.0), 40, 0.8, 0.12, |x| ends(x, 0.0, 100.0, 18.0, 0.25));
        let mut parts = vec![ink(core, 1.0)];
        for i in 0..24 {
            let x0 = 2.0 + 92.0 * (i as f64 + g.range(0.0, 0.4)) / 24.0;
            let len = g.range(1.5, 3.0);
            let t = g.range(0.12, 0.2);
            let slant = g.range(0.1, 0.3);
            let y0 = if i % 2 == 0 { -g.range(0.85, 1.05) } else { g.range(0.85, 1.25) - t - slant };
            parts.push(ink(polygon(&[(x0, y0 + slant), (x0 + len, y0), (x0 + len, y0 + t), (x0, y0 + slant + t)]), 0.6));
        }
        group(parts)
    };
    // Wax Crayon, 100 × 6 pt: a dense band with small gaps in its middle and short overlapping
    // marks along both edges.
    let crayon = {
        let mut g = Grain(0x00c0_a7e5);
        let taper = |x: f64| ends(x, 0.0, 100.0, 6.0, 0.5);
        let body = rough_band(&mut g, (0.0, 100.0), 30, 2.6, 0.2, taper);
        let gaps = slivers(&mut g, 16, 2.6, 0.34, ((0.6, 1.6), (0.15, 0.3)), taper);
        let mut parts = vec![holed(body, gaps, 0.9)];
        for i in 0..36 {
            let w = g.range(1.0, 2.2);
            let cx = (1.0 + w).max(98.0 * (i as f64 + g.range(0.0, 1.0)) / 36.0).min(99.0 - w);
            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            let h = g.range(0.4, 0.6);
            // Clear of the gaps, which stay within 0.9 pt of the middle.
            let inner = 0.9 + h;
            let cy = side * g.range(inner, (2.4 * taper(cx)).max(inner));
            let f = fleck(&mut g, cx, cy, w, h);
            parts.push(ink(f, 1.0));
        }
        group(parts)
    };
    // Charcoal Dust, 100 × 7 pt: a dark band broken into pieces, with flecks of dust either side.
    let dust = {
        let mut g = Grain(0xc4a2_c0a1);
        let mut parts = vec![];
        let mut x0 = 0.0;
        #[allow(clippy::while_float, reason = "each piece but the last is at least 14 pt long, so at most seven fit")]
        while x0 < 100.0 {
            let x1 = (x0 + g.range(14.0, 24.0)).min(100.0);
            let x1 = if 100.0 - x1 < 8.0 { 100.0 } else { x1 };
            let piece = rough_band(&mut g, (x0, x1), 10, 2.0, 0.3, |x| ends(x, 0.0, 100.0, 8.0, 0.4) * ends(x, x0, x1, 2.0, 0.3));
            parts.push(ink(piece, 1.0));
            x0 = x1 + g.range(1.5, 3.0);
        }
        for i in 0..30 {
            let cx = 2.0 + 96.0 * (i as f64 + g.range(0.2, 0.8)) / 30.0;
            let side = if g.next() < 0.5 { -1.0 } else { 1.0 };
            let s = g.range(0.15, 0.3);
            let cy = side * g.range(2.3, 3.5 - s);
            let f = fleck(&mut g, cx, cy, s, s);
            parts.push(ink(f, if i % 3 == 0 { 0.7 } else { 1.0 }));
        }
        group(parts)
    };
    let brushes = vec![
        art("Chalk Grain", chalk, Colorization::Tints),
        art("Graphite Pencil", pencil, Colorization::Tints),
        art("Wax Crayon", crayon, Colorization::Tints),
        art("Charcoal Dust", dust, Colorization::Tints),
    ];
    built("Dry Media", Document::new(100.0, 100.0), brushes)
}

/// Impact Bursts: art brushes for hit sparks, shocks and crack strokes (original game VFX art).
fn impact_bursts() -> BrushLibrary {
    let star = group(vec![
        black(polygon(&[(0.0, 0.0), (100.0, -8.0), (88.0, 0.0), (100.0, 8.0)])),
        black(polygon(&[(12.0, 0.0), (70.0, -14.0), (62.0, 0.0), (70.0, 14.0)])),
        black(polygon(&[(20.0, 0.0), (48.0, -18.0), (42.0, 0.0), (48.0, 18.0)])),
        black(polygon(&[(28.0, 0.0), (40.0, -10.0), (36.0, 0.0), (40.0, 10.0)])),
    ]);
    let ring_shock =
        group(vec![ring(Point::new(50.0, 0.0), 18.0, 14.0), ring(Point::new(50.0, 0.0), 28.0, 25.0), ring(Point::new(50.0, 0.0), 38.0, 36.0)]);
    let slash = {
        let n = 40;
        let half = |x: f64| {
            let t = x / 100.0;
            let arch = 10.0 * (t * std::f64::consts::PI).sin();
            1.4 + 2.2 * (1.0 - (t - 0.5).abs() * 2.0).max(0.0) + arch * 0.05
        };
        let mid = |x: f64| 8.0 * ((x / 100.0) * std::f64::consts::PI).sin() - 4.0;
        let xs = |i: usize| 100.0 * i as f64 / n as f64;
        let mut pts: Vec<Point> = (0..=n).map(xs).map(|x| Point::new(x, mid(x) - half(x))).collect();
        pts.extend((0..n).rev().map(xs).map(|x| Point::new(x, mid(x) + half(x))));
        PathData::single(SubPath::polyline(&pts, true))
    };
    let spark_fan = group(vec![
        black(polygon(&[(0.0, 0.0), (55.0, -16.0), (48.0, -12.0)])),
        black(polygon(&[(0.0, 0.0), (70.0, -6.0), (62.0, -2.0)])),
        black(polygon(&[(0.0, 0.0), (100.0, 0.0), (90.0, 2.0)])),
        black(polygon(&[(0.0, 0.0), (70.0, 6.0), (62.0, 2.0)])),
        black(polygon(&[(0.0, 0.0), (55.0, 16.0), (48.0, 12.0)])),
        black(polygon(&[(0.0, 0.0), (35.0, -10.0), (30.0, -6.0)])),
        black(polygon(&[(0.0, 0.0), (35.0, 10.0), (30.0, 6.0)])),
    ]);
    let debris = group(vec![
        black(shapes::rectangle(Rect::new(4.0, -3.0, 12.0, 1.0))),
        black(polygon(&[(18.0, 2.0), (28.0, -2.0), (30.0, 4.0)])),
        black(shapes::rectangle(Rect::new(36.0, -4.0, 44.0, -1.0))),
        black(polygon(&[(50.0, 1.0), (58.0, 5.0), (62.0, -2.0)])),
        black(shapes::rectangle(Rect::new(68.0, -2.0, 78.0, 2.0))),
        black(polygon(&[(82.0, -4.0), (90.0, -1.0), (88.0, 3.0)])),
        black(shapes::rectangle(Rect::new(92.0, 0.0, 100.0, 3.0))),
    ]);
    let crack = band(100.0, 1.4, 48, |x| {
        let t = (x / 8.0).floor();
        let local = (x / 8.0) - t;
        let amp = if (t as i32) % 3 == 0 {
            5.0
        } else if (t as i32) % 3 == 1 {
            -3.5
        } else {
            2.0
        };
        if (t as i32) % 2 == 0 { amp * local } else { amp * (1.0 - local) }
    });
    let brushes = vec![
        art("Star Burst", star, Colorization::Tints),
        art("Ring Shock", ring_shock, Colorization::Tints),
        art("Slash Arc", black(slash), Colorization::Tints),
        art("Spark Fan", spark_fan, Colorization::Tints),
        art("Debris Spray", debris, Colorization::Tints),
        art("Crack Line", black(crack), Colorization::Tints),
    ];
    built("Impact Bursts", Document::new(100.0, 100.0), brushes)
}

// ---------- commands ----------

fn builtin_info(b: &BuiltinBrushLibrary) -> LibraryInfo {
    LibraryInfo { id: b.id.into(), name: b.name.into(), category: "builtIn" }
}

/// Every brush library, in menu order: built-in, User Defined, loaded.
pub fn libraries(s: &Session) -> Vec<LibraryInfo> {
    BUILTIN.iter().map(builtin_info).chain(s.brush_libraries.infos().cloned()).collect()
}

/// Library `key` (an id, or a name in any case) with its info.
pub fn library(s: &Session, key: &str) -> Option<(LibraryInfo, Arc<BrushLibrary>)> {
    if let Some(found) = s.brush_libraries.get(key) {
        return Some(found);
    }
    if let Some(found) = concealed_library_id(s, key).and_then(|id| s.brush_libraries.get(&id)) {
        return Some(found);
    }
    if let Some(b) = BUILTIN.iter().find(|b| b.id == key) {
        return Some((builtin_info(b), builtin_library(b.id)?));
    }
    if let Some(id) = libraries(s).into_iter().find(|l| l.name.eq_ignore_ascii_case(key)).map(|l| l.id) {
        return library(s, &id);
    }
    // Keep the short built-in alias, but let a user or loaded library own its display name.
    let b = key.eq_ignore_ascii_case("Artistic").then(|| BUILTIN.iter().find(|b| b.id == "artistic")).flatten()?;
    Some((builtin_info(b), builtin_library(b.id)?))
}

fn library_param(s: &Session, p: &Value, cmd: &str) -> Result<(LibraryInfo, Arc<BrushLibrary>)> {
    let key = str_param(p, "library").ok_or_else(|| bad(cmd, "missing `library` (see brush.libraries)"))?;
    library(s, key).ok_or_else(|| bad(cmd, format!("no brush library `{key}` (see brush.libraries)")))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    s.brush_libraries.rescan();
    let concealed = concealed_library_ids(s, []);
    let libs: Vec<Value> = libraries(s)
        .into_iter()
        .map(|l| {
            let count = library(s, &l.id).map_or(0, |(_, lib)| lib.len());
            let (id, path) = (shown_id(&concealed, &l.id), s.brush_libraries.shown_path(&l.id));
            json!({"id": id, "name": l.name, "category": l.category, "count": count, "path": path})
        })
        .collect();
    Ok(json!({ "libraries": libs, "userFolder": s.brush_libraries.shown_user_dir() }))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let (info, lib) = library_param(s, p, "brush.library")?;
    let brushes: Vec<Value> = lib.brushes.iter().map(|b| json!({"name": b.name, "type": b.kind.type_id()})).collect();
    Ok(json!({"id": shown_library_id(s, &info.id), "name": info.name, "category": info.category, "brushes": brushes}))
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.addFromLibrary";
    let (info, lib) = library_param(s, p, C)?;
    let mut names = recorded_names(p, C)?;
    names.extend(super::recorded_text(p, "name", C)?.map(str::to_string));
    if let Some(n) = names.iter().find(|n| lib.brush(n).is_none()) {
        return Err(bad(C, format!("no brush `{n}` in `{}`", lib.name)));
    }
    let mut picked: Vec<String> = if names.is_empty() { lib.brushes.iter().map(|b| b.name.clone()).collect() } else { names };
    // Each once, in the order asked for.
    let mut seen = HashSet::new();
    picked.retain(|n| seen.insert(n.clone()));
    let apply = recorded_switch_or(p, "apply", false, C)?;
    if apply && picked.is_empty() {
        return Err(bad(C, format!("`{}` has no brushes to apply", lib.name)));
    }
    let choices = SwatchChoices::parse(C, p)?;
    let clip = Clipboard::gather(&lib.doc, picked.iter().map(|n| stroke(n)).collect());
    // The typing `s.edit` would settle first is settled before the probe below, so the document
    // the edit installs is the one it starts from.
    if !s.previewing && super::typing_in_progress(s) {
        super::settle_interaction(s)?;
    }
    let st = s.doc()?;
    let before: HashSet<String> = brush::library(&st.doc).into_iter().map(|b| b.name).collect();
    // A library brush's name in the document: its own, or the one the import gave it.
    let target = |renamed: &[Value], n: &str| -> String {
        let to = renamed.iter().find(|r| r["kind"] == "brush" && r["from"] == n).and_then(|r| r["to"].as_str());
        to.unwrap_or(n).to_string()
    };
    // Where the brushes land, worked out on a copy that the edit then installs: nothing to add and
    // nothing to apply is no edit, and a click that only applies brushes the document has is
    // named for that.
    let mut probe = (*st.doc).clone();
    let imported = clip.import_into(&mut probe, &choices, false)?;
    let doc_names: Vec<String> = picked.iter().map(|n| target(&imported.renamed, n)).collect();
    let paths = if apply { brush_targets(&st.doc, &roots(s, p)?) } else { vec![] };
    let look = brush_stroke(s);
    if imported.added > 0 || !paths.is_empty() {
        let label = if imported.added > 0 { "Add to Brushes" } else { "Apply Brush" };
        s.edit(label, |d, _| {
            *d = probe;
            if let Some(first) = doc_names.first() {
                d.unknown.insert(brush::CURRENT_KEY.into(), json!(first));
                apply_brush(d, &paths, first, &look);
            }
            Ok(())
        })?;
    } else if let Some(first) = doc_names.first() {
        s.execute("brush.setCurrent", &json!({ "name": first }))?;
    }
    let (added, existing): (Vec<&String>, Vec<&String>) = doc_names.iter().partition(|n| !before.contains(*n));
    let applied: Vec<u64> = paths.iter().map(|id| id.0).collect();
    let mut out = json!({"library": shown_library_id(s, &info.id), "names": doc_names, "added": added, "existing": existing, "applied": applied});
    if imported.added > 0 {
        Imported::warn(s.brush_libraries.notes(&info.id), &mut out);
    }
    Imported::warn(&imported.warnings, &mut out);
    Ok(out)
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.saveLibrary";
    let st = s.doc()?;
    let name = super::trimmed_param(p, "name", C)?.map_or_else(|| st.save_stem(), str::to_string);
    let lib = BrushLibrary::from_document(&st.doc, &recorded_names(p, C)?, name).map_err(|e| bad(C, e))?;
    if lib.is_empty() {
        return Err(bad(C, "the document has no brushes to save"));
    }
    let mut out = json!({ "count": lib.len() });
    let bytes = encoded(&lib, C)?;
    let files = super::fileio::DataFiles::of(s, C);
    s.brush_libraries.write(p, &lib.name, BRUSHES_EXT, FileData::Binary(bytes), &mut out, &files)?;
    Ok(out)
}

/// The bytes of a file holding library `lib`, for command `cmd`.
fn encoded(lib: &BrushLibrary, cmd: &str) -> Result<Vec<u8>> {
    let doc = super::links::with_previews_apart(&lib.doc);
    vectorcraft_format::save_with(&doc, &vectorcraft_format::SaveOptions::for_doc(&doc)).map_err(|e| bad(cmd, e.to_string()))
}

fn load(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.loadLibrary";
    let mut warnings = vec![];
    let (info, lib) = s.brush_libraries.load(p, C, |held, file| {
        let mut loaded = super::fileio::load_library_document(file, held, p, C)?;
        if loaded.preview_only {
            return Err(bad(C, "only this Affinity file's embedded preview could be read; use File › Open to see it with its warning"));
        }
        warnings = loaded.take_library_notes();
        BrushLibrary::from_document(&loaded.doc, &[], stem(file).to_string()).map_err(|e| bad(C, e))
    })?;
    Ok(json!({"library": shown_library_id(s, &info.id), "name": info.name, "count": lib.len(), "warnings": warnings}))
}
