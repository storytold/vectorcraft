//! Symbol libraries (Window → Symbol Libraries, the Symbols panel's library button): read-only sets
//! of symbols the library panel shows. A library is a document holding the symbols with the
//! resources they use (nested symbols, patterns, swatches, brushes, graphic styles, images) and
//! their Symbol Options; saved, it is a native `.vectorcraft` file, which File › Open also opens.
//! The built-in libraries are generated here ([`BUILTIN`]); User Defined ones are the `.vectorcraft`
//! files in the user library folder ([`Libraries`]), and Other Library… loads the symbols of any
//! document VectorCraft opens. `symbol.addFromLibrary` copies symbols into the document;
//! `symbol.saveLibrary` writes the document's.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use craft_geom::{Affine, Anchor, AnchorKind, PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Symbol, SymbolNineSlice, VariantLookup};

use super::brushsym::{CURRENT_SYMBOL, Placement, natural_size, normalize, place_xf, set_natural_size};
use super::clipboard::Clipboard;
use super::clipboard::resources::{Imported, SwatchChoices};
use super::swatchlib::recorded_names;
use super::swatchlib::{
    Commands, FileData, LibraryFile, LibraryInfo, concealed_library_id, concealed_library_ids, has_folder, shown_id, shown_library_id, stem,
};
use super::{CommandSpec, Result, Session, always, bad, cmd, has_doc, number_or, recorded_switch_or, str_param, u64_req};

/// The commands for User Defined symbol libraries.
const USER: Commands<SymbolLibrary> = Commands {
    rename: "symbol.renameLibrary",
    delete: "symbol.deleteLibrary",
    list: "symbol.libraries",
    noun: "symbol library",
    of: |s| &mut s.symbol_libraries,
    all: libraries,
    find: library,
};

/// The extension of saved symbol libraries: native documents.
pub const SYMBOLS_EXT: &str = vectorcraft_format::EXTENSION;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "symbol.libraries",
            "Symbol Libraries",
            [],
            None,
            "{} → {libraries: [{id, name, category: \"builtIn\"|\"user\" (User Defined: the .vectorcraft files in the user library folder, rescanned now)|\"loaded\" (symbol.loadLibrary), count, path?}], userFolder} every symbol library the library panel opens, in menu order",
            always,
            list
        ),
        cmd!(
            query "symbol.library",
            "Symbol Library",
            [],
            None,
            "{library: id or name} → {id, name, category, symbols: [{name, size: [w, h], registration: 0..8, exportType}] (as symbol.list)}",
            always,
            get
        ),
        cmd!(
            "symbol.addFromLibrary",
            "Add to Symbols",
            ["Window", "Symbol Libraries"],
            None,
            "{library: id or name, name? | names?: [symbol names in the library] (default: all of it), place?: false (also place an instance of the first one, its registration point at x, y: default the first artboard's centre, in the stacking order symbol.place gives it, Draw Behind included), x?, y?, swatchConflict? (as edit.paste)} copy library symbols into the document's Symbols as one undo step (with the place), with their Symbol Options and the resources they use (the symbols they nest, patterns, swatches, brushes, graphic styles, images). A symbol the document already has (same name and art) isn't added again; a name another symbol has gets a number (\"Star 2\"). The first one becomes the current symbol → {library, names: [each symbol's name in the document], added: [names added], existing: [names already there], placed?: id, warning?: what the import left out, such as Text Wrap shapes kept as saved}",
            has_doc,
            add
        ),
        cmd!(
            "symbol.placeFromDocument",
            "Place Symbol Instance",
            [],
            None,
            "{sourceDocument: uid, name: a symbol of that document, x?, y?} place an instance of a symbol of another open document so its registration point is at (x, y) (default: the first artboard's center), in the stacking order symbol.place gives it (Draw Behind included), as a symbol dragged from that document's Symbols panel onto the canvas is placed. The symbol, the symbols it nests and the resources they use are added as a drop of art from that document adds them, in the same undo step as the instance: a symbol the active document already has with the same name, art and Symbol Options is used, and one with the same name but other art or Symbol Options gets a number (\"Leaf 2\"); each symbol added takes its Symbol Options along. When sourceDocument is the active document, its own symbol is placed, as symbol.place places it. An error, with no edit, when that document is no longer open or has no symbol `name` → {id, name: the symbol's name in the active document, warning?: as symbol.addFromLibrary}",
            has_doc,
            place_from_document
        ),
        cmd!(
            "symbol.saveLibrary",
            "Save Symbol Library…",
            ["Window", "Symbols"],
            None,
            "{path?, names?: [symbol names] (default: all), name?: library name (default: the document's), user?: false (save into the user library folder, listed under User Defined)} save the document's symbols, with their Symbol Options and the resources they use, as a symbol library: a .vectorcraft document holding only them → {path, count, library?: id when saved to the user folder}; without path or user → {dataBase64: the file's bytes, count}",
            has_doc,
            save
        ),
        cmd!(
            "symbol.loadLibrary",
            "Other Library…",
            ["Window", "Symbol Libraries"],
            None,
            "{path? | data?: file text | dataBase64?, name?: file name (default: the path's)} load the symbols of any document VectorCraft opens (see document.formats), a saved symbol library included, for the library panel (Window → Symbol Libraries lists it until the app quits; a file of the user library folder, or a file with the same bytes as one there, opens as that User Defined library) → {library: id, name, count, warnings: [the document's import notes, those of what was left out first; path finds the files an SVG, DXF or DWG links to]}",
            always,
            load
        ),
        cmd!(
            "symbol.copyLibraryToUser",
            "Copy Symbol Library to User Defined",
            ["Window", "Symbol Libraries"],
            None,
            "{library: id or name of a loaded library (category \"loaded\", symbol.loadLibrary)} copy it, unless its file changed since it was loaded, into the user library folder of the desktop app, whose libraries VectorCraft lists as User Defined every time it starts → {library: the copy's id, name, copied: false when the folder already has the same file, path?}. A .vectorcraft file is copied as it is; the symbols of any other document are written to one. No file is replaced. Not an undo step",
            has_user_folder,
            copy_to_user
        ),
        cmd!(
            "symbol.renameLibrary",
            "Rename Symbol Library",
            ["Window", "Symbol Libraries"],
            None,
            "{library: id or name of a User Defined library, name: its new name (1 to 256 characters, without white space around it; another symbol library can't have it, compared without case)} rename a library in the user library folder → {library: its id now, name, renamed: false when it has that name already, path?}. A symbol library is named after its file, which gets `-` for characters a file name can't have and never replaces another file. Open panels and settings follow. An error, with the libraries listed again, when the file was changed since it was listed. Not an undo step",
            has_user_folder,
            |s, p| USER.rename(s, p)
        ),
        cmd!(
            "symbol.deleteLibrary",
            "Delete Symbol Library",
            ["Window", "Symbol Libraries"],
            None,
            "{library: id or name of a User Defined library, sha256?: the hexadecimal SHA-256 of the only version of its file to delete} delete a library and its file from the user library folder → {library, name, deleted: false when the file was gone already}. This can't be undone, and runs without asking. Symbols already in documents stay. Built-in and loaded libraries can't be deleted. An error, with the libraries listed again, when the file was changed since it was listed",
            has_user_folder,
            |s, p| USER.delete(s, p)
        ),
    ]
}

/// There is a user library folder for symbol libraries (the desktop app sets one).
fn has_user_folder(s: &Session) -> std::result::Result<(), String> {
    has_folder(&s.symbol_libraries)
}

fn copy_to_user(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.copyLibraryToUser";
    USER.copy(s, p, C, SYMBOLS_EXT, |lib| encoded(lib, C))
}

/// A symbol library: its name and a document holding its symbols (in panel order) with the
/// resources they use and their Symbol Options; the document has no art of its own.
#[derive(Clone, Debug)]
pub struct SymbolLibrary {
    pub name: String,
    pub doc: Document,
}

impl Default for SymbolLibrary {
    fn default() -> Self {
        Self { name: String::new(), doc: Document::new(100.0, 100.0) }
    }
}

impl SymbolLibrary {
    pub fn len(&self) -> usize {
        self.doc.symbols.len()
    }
    pub fn is_empty(&self) -> bool {
        self.doc.symbols.is_empty()
    }
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.doc.symbols.iter().find(|s| s.name == name)
    }

    /// Document `src`'s symbols `names` (empty: all the Symbols panel lists, in panel order) as a
    /// library named `name`: the symbols, the symbols they nest and every other resource they use,
    /// with their Symbol Options. An error when the library would copy the opacity masks shared in their
    /// art into too many objects.
    pub fn from_document(src: &Document, names: &[String], name: String) -> std::result::Result<Self, String> {
        // Each name's first place in the panel, looked up rather than scanned for: scanning the
        // symbols for each one made a library of N symbols cost N² comparisons.
        let mut order: HashMap<&str, usize> = HashMap::new();
        for (i, s) in src.symbols.iter().enumerate() {
            order.entry(s.name.as_str()).or_insert(i);
        }
        if let Some(n) = names.iter().find(|n| !order.contains_key(n.as_str())) {
            return Err(format!("no symbol `{n}`"));
        }
        let wanted: HashSet<&str> = names.iter().map(String::as_str).collect();
        let variants = VariantLookup::default();
        let picked = src.symbols.iter().filter(|s| match names.is_empty() {
            true => variants.base(src, &s.name).is_none(),
            false => wanted.contains(s.name.as_str()),
        });
        let clip = Clipboard::gather(src, picked.map(|s| instance(&s.name)).collect());
        clip.check_document_masks().map_err(|e| e.to_string())?;
        let mut doc = clip.to_document();
        for l in &mut doc.layers {
            if let Some(ch) = Arc::make_mut(l).children_mut() {
                ch.clear();
            }
        }
        // The panel order of the document they came from.
        doc.symbols.sort_by_key(|s| order.get(s.name.as_str()).copied());
        for s in &doc.symbols.clone() {
            copy_options(src, &s.name, &mut doc, &s.name);
        }
        doc.title = name.clone();
        Ok(Self { name, doc })
    }
}

impl LibraryFile for SymbolLibrary {
    const EXTS: &[&str] = &[SYMBOLS_EXT];
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String> {
        let file = vectorcraft_format::load_file(bytes).map_err(|e| e.to_string())?;
        Ok((SymbolLibrary::from_document(&file.doc, &[], stem.to_string())?, file.depth_notes))
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// User Defined and loaded symbol libraries.
pub type Libraries = super::swatchlib::Libraries<SymbolLibrary>;

/// A library generated in code.
pub struct BuiltinSymbolLibrary {
    pub id: &'static str,
    pub name: &'static str,
    make: fn() -> SymbolLibrary,
}

/// The built-in symbol libraries, in menu order: original art generated in code.
pub const BUILTIN: &[BuiltinSymbolLibrary] = &[
    BuiltinSymbolLibrary { id: "basic-shapes", name: "Basic Shapes", make: basic_shapes },
    BuiltinSymbolLibrary { id: "ui-frames", name: "UI Frames", make: ui_frames },
    BuiltinSymbolLibrary { id: "map-markers", name: "Map Markers", make: map_markers },
    BuiltinSymbolLibrary { id: "inventory-icons", name: "Inventory Icons", make: inventory_icons },
    BuiltinSymbolLibrary { id: "skill-icons", name: "Skill Icons", make: skill_icons },
    BuiltinSymbolLibrary { id: "weather-icons", name: "Weather Icons", make: weather_icons },
    BuiltinSymbolLibrary { id: "nature-icons", name: "Nature Icons", make: nature_icons },
    BuiltinSymbolLibrary { id: "media-controls", name: "Media Controls", make: media_controls },
    BuiltinSymbolLibrary { id: "currency-tokens", name: "Currency Tokens", make: currency_tokens },
    BuiltinSymbolLibrary { id: "world-props", name: "World Props", make: world_props },
    BuiltinSymbolLibrary { id: "party-roles", name: "Party Roles", make: party_roles },
    BuiltinSymbolLibrary { id: "loot-chests", name: "Loot Chests", make: loot_chests },
    BuiltinSymbolLibrary { id: "resource-nodes", name: "Resource Nodes", make: resource_nodes },
    BuiltinSymbolLibrary { id: "quest-marks", name: "Quest Marks", make: quest_marks },
    BuiltinSymbolLibrary { id: "status-pips", name: "Status Pips", make: status_pips },
    BuiltinSymbolLibrary { id: "vehicle-icons", name: "Vehicle Icons", make: vehicle_icons },
    BuiltinSymbolLibrary { id: "dialogue-ui", name: "Dialogue UI", make: dialogue_ui },
    BuiltinSymbolLibrary { id: "crafting-stations", name: "Crafting Stations", make: crafting_stations },
    BuiltinSymbolLibrary { id: "arrow-marks", name: "Arrow Marks", make: arrow_marks },
    BuiltinSymbolLibrary { id: "ui-badges", name: "UI Badges", make: ui_badges },
    BuiltinSymbolLibrary { id: "hazard-signs", name: "Hazard Signs", make: hazard_signs },
    BuiltinSymbolLibrary { id: "tool-icons", name: "Tool Icons", make: tool_icons },
];

/// Built-in library `id`, made once.
fn builtin_library(id: &str) -> Option<Arc<SymbolLibrary>> {
    static MADE: LazyLock<Vec<Arc<SymbolLibrary>>> = LazyLock::new(|| BUILTIN.iter().map(|b| Arc::new((b.make)())).collect());
    BUILTIN.iter().position(|b| b.id == id).and_then(|i| MADE.get(i).cloned())
}

/// Basic Shapes: plain filled and outlined shapes, 40 pt (the arrow 48 × 32 pt).
fn basic_shapes() -> SymbolLibrary {
    let square = Rect::new(-20.0, -20.0, 20.0, 20.0);
    let c = Point::ZERO;
    let arrow = [(-24.0, -6.0), (4.0, -6.0), (4.0, -16.0), (24.0, 0.0), (4.0, 16.0), (4.0, 6.0), (-24.0, 6.0)];
    let arrow: Vec<Point> = arrow.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let shapes = [
        ("Circle", shapes::ellipse(square), "#2f80c9"),
        ("Square", shapes::rectangle(square), "#d9534f"),
        ("Rounded Square", shapes::rounded_rectangle(square, 8.0), "#f0ad4e"),
        ("Triangle", shapes::polygon(c, 22.0, 3, 0.0), "#5cb85c"),
        ("Diamond", shapes::polygon(c, 20.0, 4, 0.0), "#8e5bc6"),
        ("Hexagon", shapes::polygon(c, 20.0, 6, 0.0), "#1fa39b"),
        ("Star", shapes::star(c, 21.0, 9.0, 5, 0.0), "#f2c233"),
        ("Burst", shapes::star(c, 21.0, 15.0, 12, 0.0), "#e8743b"),
        ("Arrow", craft_geom::PathData::single(craft_geom::SubPath::polyline(&arrow, true)), "#4a5a6a"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in shapes {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        // The outline: the fill, darkened.
        let edge = fill.lerp(&Color::BLACK, 0.4);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.0));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Basic Shapes".into();
    SymbolLibrary { name: "Basic Shapes".into(), doc }
}

/// UI Frames: panel, button and bar HUD chrome with default 9-slice guides (original art).
fn ui_frames() -> SymbolLibrary {
    // Heights keep default 9-slice (0.25) past each corner radius so a vertical resize
    // stretches only the flat middle, not the curves.
    let frames = [
        ("Panel", Rect::new(-48.0, -36.0, 48.0, 36.0), 10.0, "#2b3340", "#8aa0b8"),
        ("Button", Rect::new(-36.0, -18.0, 36.0, 18.0), 8.0, "#3a6ea5", "#d7e6f5"),
        ("Bar", Rect::new(-56.0, -24.0, 56.0, 24.0), 10.0, "#1f6b4a", "#b7e0c9"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, rect, radius, fill_hex, edge_hex) in frames {
        let fill = Color::from_hex(fill_hex).unwrap_or(Color::BLACK);
        let edge = Color::from_hex(edge_hex).unwrap_or(Color::BLACK);
        let id = doc.alloc_id();
        let art = Node::path(id, shapes::rounded_rectangle(rect, radius), Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.5));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
        doc.set_symbol_nine_slice(name, Some(SymbolNineSlice::default()));
    }
    doc.title = "UI Frames".into();
    SymbolLibrary { name: "UI Frames".into(), doc }
}

/// Map Markers: pin, flag, crosshair and checkpoint for map/HUD art (original, no 9-slice).
fn map_markers() -> SymbolLibrary {
    let c = Point::ZERO;
    let pin = [(0.0, 22.0), (-9.0, 4.0), (-12.0, -6.0), (-8.0, -16.0), (0.0, -20.0), (8.0, -16.0), (12.0, -6.0), (9.0, 4.0)];
    let flag = [(-16.0, 22.0), (-12.0, 22.0), (-12.0, -8.0), (18.0, -14.0), (-12.0, -20.0), (-12.0, -22.0), (-16.0, -22.0)];
    let pin: Vec<Point> = pin.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let flag: Vec<Point> = flag.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let markers = [
        ("Pin", craft_geom::PathData::single(craft_geom::SubPath::polyline(&pin, true)), "#e74c3c"),
        ("Flag", craft_geom::PathData::single(craft_geom::SubPath::polyline(&flag, true)), "#3498db"),
        ("Crosshair", shapes::star(c, 20.0, 5.0, 4, 0.0), "#2c3e50"),
        ("Checkpoint", shapes::polygon(c, 18.0, 4, 0.0), "#27ae60"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in markers {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Map Markers".into();
    SymbolLibrary { name: "Map Markers".into(), doc }
}

/// Inventory Icons: sword, shield, potion, key and gem for loot/RPG art (original, no 9-slice).
fn inventory_icons() -> SymbolLibrary {
    let c = Point::ZERO;
    let sword = [
        (0.0, -22.0),
        (3.0, -10.0),
        (3.0, 6.0),
        (8.0, 8.0),
        (8.0, 12.0),
        (3.0, 12.0),
        (3.0, 20.0),
        (-3.0, 20.0),
        (-3.0, 12.0),
        (-8.0, 12.0),
        (-8.0, 8.0),
        (-3.0, 6.0),
        (-3.0, -10.0),
    ];
    let shield = [(0.0, -20.0), (16.0, -12.0), (14.0, 8.0), (0.0, 20.0), (-14.0, 8.0), (-16.0, -12.0)];
    let potion =
        [(-4.0, -20.0), (4.0, -20.0), (4.0, -12.0), (10.0, -6.0), (12.0, 6.0), (8.0, 18.0), (-8.0, 18.0), (-12.0, 6.0), (-10.0, -6.0), (-4.0, -12.0)];
    let key = [
        (-4.0, -18.0),
        (4.0, -18.0),
        (6.0, -14.0),
        (6.0, -8.0),
        (4.0, -6.0),
        (4.0, 16.0),
        (8.0, 16.0),
        (8.0, 20.0),
        (-2.0, 20.0),
        (-2.0, 12.0),
        (0.0, 12.0),
        (0.0, -6.0),
        (-4.0, -8.0),
        (-6.0, -14.0),
    ];
    let sword: Vec<Point> = sword.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let shield: Vec<Point> = shield.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let potion: Vec<Point> = potion.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let key: Vec<Point> = key.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let icons = [
        ("Sword", craft_geom::PathData::single(craft_geom::SubPath::polyline(&sword, true)), "#95a5a6"),
        ("Shield", craft_geom::PathData::single(craft_geom::SubPath::polyline(&shield, true)), "#3498db"),
        ("Potion", craft_geom::PathData::single(craft_geom::SubPath::polyline(&potion, true)), "#9b59b6"),
        ("Key", craft_geom::PathData::single(craft_geom::SubPath::polyline(&key, true)), "#f1c40f"),
        ("Gem", shapes::polygon(c, 16.0, 6, 0.0), "#1abc9c"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in icons {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Inventory Icons".into();
    SymbolLibrary { name: "Inventory Icons".into(), doc }
}

/// Skill Icons: attack, defend, heal, buff and ult marks for RPG/UI art (original, no 9-slice).
fn skill_icons() -> SymbolLibrary {
    let c = Point::ZERO;
    let attack = [(-18.0, 14.0), (-6.0, 2.0), (-2.0, 6.0), (18.0, -14.0), (14.0, -18.0), (-6.0, -2.0), (-10.0, 2.0), (-18.0, 6.0)];
    let defend = [(0.0, -18.0), (14.0, -10.0), (12.0, 6.0), (0.0, 18.0), (-12.0, 6.0), (-14.0, -10.0)];
    let heal = [
        (-4.0, -18.0),
        (4.0, -18.0),
        (4.0, -4.0),
        (18.0, -4.0),
        (18.0, 4.0),
        (4.0, 4.0),
        (4.0, 18.0),
        (-4.0, 18.0),
        (-4.0, 4.0),
        (-18.0, 4.0),
        (-18.0, -4.0),
        (-4.0, -4.0),
    ];
    let buff = [(0.0, -18.0), (10.0, -2.0), (4.0, -2.0), (4.0, 18.0), (-4.0, 18.0), (-4.0, -2.0), (-10.0, -2.0)];
    let attack: Vec<Point> = attack.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let defend: Vec<Point> = defend.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let heal: Vec<Point> = heal.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let buff: Vec<Point> = buff.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let icons = [
        ("Attack", craft_geom::PathData::single(craft_geom::SubPath::polyline(&attack, true)), "#e74c3c"),
        ("Defend", craft_geom::PathData::single(craft_geom::SubPath::polyline(&defend, true)), "#3498db"),
        ("Heal", craft_geom::PathData::single(craft_geom::SubPath::polyline(&heal, true)), "#2ecc71"),
        ("Buff", craft_geom::PathData::single(craft_geom::SubPath::polyline(&buff, true)), "#f1c40f"),
        ("Ult", shapes::star(c, 18.0, 7.0, 8, 0.0), "#9b59b6"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in icons {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Skill Icons".into();
    SymbolLibrary { name: "Skill Icons".into(), doc }
}

/// Weather Icons: sun, moon, cloud, rain, thunder and snow for weather/status art (original, no 9-slice).
fn weather_icons() -> SymbolLibrary {
    // 1. Sun: Central circular disk with radial rays.
    let mut sun_subpaths = Vec::new();
    sun_subpaths.extend(shapes::ellipse(Rect::new(-8.5, -8.5, 8.5, 8.5)).subpaths);
    for i in 0..8 {
        let angle = (i as f64) * std::f64::consts::PI / 4.0;
        let (sin, cos) = angle.sin_cos();
        let r_in = 11.5;
        let r_out = 18.5;
        let w = 1.5;
        let p1 = Point::new(r_in * cos - w * sin, r_in * sin + w * cos);
        let tip = Point::new(r_out * cos, r_out * sin);
        let p2 = Point::new(r_in * cos + w * sin, r_in * sin - w * cos);
        sun_subpaths.push(SubPath::polyline(&[p1, tip, p2], true));
    }
    let sun = PathData::new(sun_subpaths);

    // 2. Moon: Crescent moon shape.
    let moon_anchors = vec![
        Anchor { p: Point::new(3.0, -17.0), h_in: Point::new(-2.0, -10.0), h_out: Point::new(-8.0, -17.0), kind: AnchorKind::Corner },
        Anchor { p: Point::new(-16.0, 0.0), h_in: Point::new(-16.0, -9.0), h_out: Point::new(-16.0, 9.0), kind: AnchorKind::Smooth },
        Anchor { p: Point::new(5.0, 16.0), h_in: Point::new(-6.0, 16.0), h_out: Point::new(0.0, 8.0), kind: AnchorKind::Corner },
        Anchor { p: Point::new(-4.0, -1.0), h_in: Point::new(-4.0, 6.0), h_out: Point::new(-4.0, -8.0), kind: AnchorKind::Smooth },
    ];
    let moon = PathData::single(SubPath::new(moon_anchors, true));

    // Helper for cloud contour
    let cloud_subpath = |offset_y: f64, scale: f64| -> SubPath {
        let mut pts = Vec::new();
        let base_y = 8.0 * scale + offset_y;
        pts.push(Point::new(9.0 * scale, base_y));
        pts.push(Point::new(-9.0 * scale, base_y));

        let c1 = Point::new(-9.0 * scale, 2.0 * scale + offset_y);
        let r1 = 6.0 * scale;
        let steps_lobe = 8;
        for i in 1..=steps_lobe {
            let a = std::f64::consts::FRAC_PI_2 + (i as f64) * std::f64::consts::PI / (steps_lobe as f64);
            pts.push(Point::new(c1.x + r1 * a.cos(), c1.y + r1 * a.sin()));
        }

        let c2 = Point::new(0.0, -3.0 * scale + offset_y);
        let r2 = 9.0 * scale;
        let a_start = -2.973;
        let a_end = -0.169;
        let steps_top = 10;
        for i in 1..=steps_top {
            let a = a_start + (i as f64) * (a_end - a_start) / (steps_top as f64);
            pts.push(Point::new(c2.x + r2 * a.cos(), c2.y + r2 * a.sin()));
        }

        let c3 = Point::new(9.0 * scale, 2.0 * scale + offset_y);
        let r3 = 6.0 * scale;
        for i in 1..steps_lobe {
            let a = -std::f64::consts::FRAC_PI_2 + (i as f64) * std::f64::consts::PI / (steps_lobe as f64);
            pts.push(Point::new(c3.x + r3 * a.cos(), c3.y + r3 * a.sin()));
        }

        SubPath::polyline(&pts, true)
    };

    // 3. Cloud: Merged circular lobes with a flat base.
    let cloud = PathData::single(cloud_subpath(0.0, 1.0));

    // 4. Rain: Cloud outline with angled falling droplet/dash lines.
    let mut rain_subpaths = vec![cloud_subpath(-4.0, 0.9)];
    let drops = [(-6.0, 6.0), (0.0, 8.0), (6.0, 6.0)];
    for &(x0, y0) in &drops {
        let (dx, dy) = (-2.0, 6.0);
        let w = 1.0;
        let d = [Point::new(x0 + w, y0), Point::new(x0 + dx + w, y0 + dy), Point::new(x0 + dx - w, y0 + dy), Point::new(x0 - w, y0)];
        rain_subpaths.push(SubPath::polyline(&d, true));
    }
    let rain = PathData::new(rain_subpaths);

    // 5. Thunder: Angular zigzag lightning bolt polygon.
    let bolt = [(3.0, -18.0), (-8.0, -1.0), (-1.0, -1.0), (-5.0, 18.0), (8.0, 1.0), (1.0, 1.0)];
    let bolt_pts: Vec<Point> = bolt.iter().map(|&(x, y)| Point::new(x, y)).collect();
    let thunder = PathData::single(SubPath::polyline(&bolt_pts, true));

    // 6. Snow: Symmetrical snowflake with hexagonal cross and branching ticks.
    let mut snow_pts = Vec::new();
    let r_hub = 3.5;
    for k in 0..6 {
        let angle = (k as f64) * std::f64::consts::PI / 3.0;
        let (u_sin, u_cos) = angle.sin_cos();
        let u = Point::new(u_cos, u_sin);
        let v = Point::new(-u_sin, u_cos);
        let to_pt = |du: f64, dv: f64| Point::new(du * u.x + dv * v.x, du * u.y + dv * v.y);

        let valley_angle = angle - std::f64::consts::PI / 6.0;
        snow_pts.push(Point::new(r_hub * valley_angle.cos(), r_hub * valley_angle.sin()));

        snow_pts.push(to_pt(5.0, -1.0));
        snow_pts.push(to_pt(8.5, -1.0));
        snow_pts.push(to_pt(10.0, -3.0));
        snow_pts.push(to_pt(11.5, -1.0));
        snow_pts.push(to_pt(15.5, -1.0));
        snow_pts.push(to_pt(15.5, -2.5));

        snow_pts.push(to_pt(18.0, 0.0));

        snow_pts.push(to_pt(15.5, 2.5));
        snow_pts.push(to_pt(15.5, 1.0));
        snow_pts.push(to_pt(11.5, 1.0));
        snow_pts.push(to_pt(10.0, 3.0));
        snow_pts.push(to_pt(8.5, 1.0));
        snow_pts.push(to_pt(5.0, 1.0));
    }
    let snow = PathData::single(SubPath::polyline(&snow_pts, true));

    let icons = [
        ("Sun", sun, "#f39c12"),
        ("Moon", moon, "#5c6bc0"),
        ("Cloud", cloud, "#78909c"),
        ("Rain", rain, "#3498db"),
        ("Thunder", thunder, "#f1c40f"),
        ("Snow", snow, "#29b6f6"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in icons {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Weather Icons".into();
    SymbolLibrary { name: "Weather Icons".into(), doc }
}

/// Nature Icons: five original silhouettes for diagrams and reusable artwork.
fn nature_icons() -> SymbolLibrary {
    let poly = |coords: &[(f64, f64)]| {
        let points: Vec<Point> = coords.iter().map(|&(x, y)| Point::new(x, y)).collect();
        SubPath::polyline(&points, true)
    };
    let leaf = PathData::new(vec![
        poly(&[(0.0, -20.0), (12.0, -13.0), (17.0, -2.0), (12.0, 10.0), (0.0, 19.0), (-12.0, 10.0), (-17.0, -2.0), (-12.0, -13.0)]),
        poly(&[(-1.0, -13.0), (1.0, -13.0), (1.0, 20.0), (-1.0, 20.0)]),
    ]);
    let mut flower_parts = shapes::ellipse(Rect::new(-6.0, -6.0, 6.0, 6.0)).subpaths;
    for i in 0..6 {
        let angle = i as f64 * std::f64::consts::PI / 3.0;
        let (sin, cos) = angle.sin_cos();
        let x = 12.0 * cos;
        let y = 12.0 * sin;
        flower_parts.extend(shapes::ellipse(Rect::new(x - 5.5, y - 5.5, x + 5.5, y + 5.5)).subpaths);
    }
    let flower = PathData::new(flower_parts);
    let tree = PathData::new(vec![
        poly(&[(-3.0, 6.0), (3.0, 6.0), (3.0, 20.0), (-3.0, 20.0)]),
        poly(&[
            (0.0, -21.0),
            (12.0, -8.0),
            (8.0, -8.0),
            (17.0, 4.0),
            (11.0, 4.0),
            (18.0, 12.0),
            (-18.0, 12.0),
            (-11.0, 4.0),
            (-17.0, 4.0),
            (-8.0, -8.0),
            (-12.0, -8.0),
        ]),
    ]);
    let mountain = PathData::new(vec![
        poly(&[(-21.0, 17.0), (-6.0, -17.0), (2.0, 0.0), (8.0, -11.0), (21.0, 17.0)]),
        poly(&[(-12.0, -4.0), (-6.0, -17.0), (0.0, -4.0), (-5.0, -7.0), (-8.0, -3.0)]),
    ]);
    let wave = PathData::new(
        (0..3)
            .map(|row| {
                let y = row as f64 * 9.0 - 10.0;
                poly(&[
                    (-20.0, y),
                    (-14.0, y - 4.0),
                    (-8.0, y - 4.0),
                    (-2.0, y),
                    (4.0, y + 4.0),
                    (10.0, y + 4.0),
                    (16.0, y),
                    (20.0, y),
                    (20.0, y + 3.0),
                    (16.0, y + 3.0),
                    (10.0, y + 7.0),
                    (4.0, y + 7.0),
                    (-2.0, y + 3.0),
                    (-8.0, y - 1.0),
                    (-14.0, y - 1.0),
                    (-20.0, y + 3.0),
                ])
            })
            .collect(),
    );
    let icons = [
        ("Leaf", leaf, "#4f9d59"),
        ("Flower", flower, "#d977a7"),
        ("Tree", tree, "#287c53"),
        ("Mountain", mountain, "#768899"),
        ("Wave", wave, "#388fb8"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in icons {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Nature Icons".into();
    SymbolLibrary { name: "Nature Icons".into(), doc }
}

/// Media Controls: play, pause, stop, skip next, shuffle and repeat for audio/video UI art (original, no 9-slice).
fn media_controls() -> SymbolLibrary {
    // 1. Play: Right-pointing equilateral triangle.
    let play = shapes::polygon(Point::ZERO, 18.0, 3, 90.0);

    // 2. Pause: Two parallel vertical rounded bars.
    let mut pause_subpaths = Vec::new();
    pause_subpaths.extend(shapes::rounded_rectangle(Rect::new(-11.0, -15.0, -3.0, 15.0), 3.0).subpaths);
    pause_subpaths.extend(shapes::rounded_rectangle(Rect::new(3.0, -15.0, 11.0, 15.0), 3.0).subpaths);
    let pause = PathData::new(pause_subpaths);

    // 3. Stop: Rounded square.
    let stop = shapes::rounded_rectangle(Rect::new(-14.0, -14.0, 14.0, 14.0), 4.0);

    // 4. Skip Next: Right-pointing triangle with adjacent vertical bar.
    let mut skip_subpaths = Vec::new();
    let tri_pts = [Point::new(-14.0, -14.0), Point::new(6.0, 0.0), Point::new(-14.0, 14.0)];
    skip_subpaths.push(SubPath::polyline(&tri_pts, true));
    skip_subpaths.extend(shapes::rounded_rectangle(Rect::new(8.0, -14.0, 13.0, 14.0), 2.0).subpaths);
    let skip_next = PathData::new(skip_subpaths);

    // Helper for ribbon arrows with optional arrowhead
    let make_arrow = |pts: &[Point], half_w: f64, head: Option<(f64, f64)>| -> SubPath {
        let n = pts.len();
        let mut left_pts = Vec::new();
        let mut right_pts = Vec::new();

        let mut seg_normals = Vec::with_capacity(n - 1);
        let mut seg_dirs = Vec::with_capacity(n - 1);
        for i in 0..(n - 1) {
            let d = pts[i + 1] - pts[i];
            let len = (d.x * d.x + d.y * d.y).sqrt().max(1e-6);
            let dir = Point::new(d.x / len, d.y / len);
            let normal = Point::new(-dir.y, dir.x);
            seg_dirs.push(dir);
            seg_normals.push(normal);
        }

        for i in 0..n {
            let normal = if i == 0 {
                seg_normals[0]
            } else if i == n - 1 {
                seg_normals[n - 2]
            } else {
                let n1 = seg_normals[i - 1];
                let n2 = seg_normals[i];
                let avg = Point::new((n1.x + n2.x) * 0.5, (n1.y + n2.y) * 0.5);
                let len = (avg.x * avg.x + avg.y * avg.y).sqrt().max(1e-6);
                Point::new(avg.x / len, avg.y / len)
            };
            left_pts.push(Point::new(pts[i].x + normal.x * half_w, pts[i].y + normal.y * half_w));
            right_pts.push(Point::new(pts[i].x - normal.x * half_w, pts[i].y - normal.y * half_w));
        }

        let mut poly = left_pts;
        if let Some((head_w, head_len)) = head {
            let end_pt = pts[n - 1];
            let end_dir = seg_dirs[n - 2];
            let end_norm = seg_normals[n - 2];
            poly.push(Point::new(end_pt.x + end_norm.x * head_w, end_pt.y + end_norm.y * head_w));
            poly.push(Point::new(end_pt.x + end_dir.x * head_len, end_pt.y + end_dir.y * head_len));
            poly.push(Point::new(end_pt.x - end_norm.x * head_w, end_pt.y - end_norm.y * head_w));
        }
        right_pts.reverse();
        poly.extend(right_pts);
        SubPath::polyline(&poly, true)
    };

    // 5. Shuffle: Two crossing/intertwined arrows.
    let a1 = [Point::new(-14.0, -9.0), Point::new(-5.0, -9.0), Point::new(5.0, 9.0), Point::new(8.0, 9.0)];
    let a2a = [Point::new(-14.0, 9.0), Point::new(-5.0, 9.0), Point::new(-1.8, 3.24)];
    let a2b = [Point::new(1.8, -3.24), Point::new(5.0, -9.0), Point::new(8.0, -9.0)];
    let shuffle = PathData::new(vec![make_arrow(&a1, 1.4, Some((4.0, 6.0))), make_arrow(&a2a, 1.4, None), make_arrow(&a2b, 1.4, Some((4.0, 6.0)))]);

    // 6. Repeat: Looping circular arrows.
    let r_mid = 11.5;
    let r_in = 9.8;
    let r_out = 13.2;
    let head_w = 4.0;
    let tip_len = 5.0;
    let a_start = -150.0_f64.to_radians();
    let a_end = -15.0_f64.to_radians();
    let steps = 14;

    let mut top_pts = Vec::new();
    for i in 0..=steps {
        let a = a_start + (a_end - a_start) * (i as f64) / (steps as f64);
        top_pts.push(Point::new(r_out * a.cos(), r_out * a.sin()));
    }
    top_pts.push(Point::new((r_mid + head_w) * a_end.cos(), (r_mid + head_w) * a_end.sin()));
    let t_dir = Point::new(-a_end.sin(), a_end.cos());
    top_pts.push(Point::new(r_mid * a_end.cos() + tip_len * t_dir.x, r_mid * a_end.sin() + tip_len * t_dir.y));
    top_pts.push(Point::new((r_mid - head_w) * a_end.cos(), (r_mid - head_w) * a_end.sin()));
    for i in (0..=steps).rev() {
        let a = a_start + (a_end - a_start) * (i as f64) / (steps as f64);
        top_pts.push(Point::new(r_in * a.cos(), r_in * a.sin()));
    }

    let bottom_pts: Vec<Point> = top_pts.iter().map(|p| Point::new(-p.x, -p.y)).collect();

    let repeat = PathData::new(vec![SubPath::polyline(&top_pts, true), SubPath::polyline(&bottom_pts, true)]);

    let icons = [
        ("Play", play, "#2ecc71"),
        ("Pause", pause, "#f39c12"),
        ("Stop", stop, "#e74c3c"),
        ("Skip Next", skip_next, "#3498db"),
        ("Shuffle", shuffle, "#9b59b6"),
        ("Repeat", repeat, "#1abc9c"),
    ];
    let mut doc = Document::new(100.0, 100.0);
    for (name, path, hex) in icons {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, name, Some(size));
    }
    doc.title = "Media Controls".into();
    SymbolLibrary { name: "Media Controls".into(), doc }
}

/// An instance of symbol `name` (what the resource gathering follows).
fn instance(name: &str) -> Node {
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// Symbol `from`'s Symbol Options in `src` (natural size, registration, export type, 9-slice
/// guides, Align to Pixel Grid) given to symbol `to` of `d`.
fn copy_options(src: &Document, from: &str, d: &mut Document, to: &str) {
    set_natural_size(d, to, Some(natural_size(src, from)));
    d.set_symbol_registration(to, src.symbol_registration(from));
    d.set_symbol_export_type(to, src.symbol_export_type(from));
    d.set_symbol_nine_slice(to, src.symbol_nine_slice(from));
    d.set_symbol_pixel_aligned(to, src.symbol_pixel_aligned(from));
}

/// Currency Tokens: original game/UI marks (no 9-slice).
fn currency_tokens() -> SymbolLibrary {
    let c = Point::ZERO;
    solid_icons(
        "Currency Tokens",
        [
            ("Coin", shapes::ellipse(Rect::new(-14.0, -14.0, 14.0, 14.0)), "#f1c40f"),
            ("Gem Shard", poly(&[(0.0, -18.0), (10.0, -4.0), (6.0, 16.0), (-6.0, 16.0), (-10.0, -4.0)]), "#1abc9c"),
            ("Ticket", poly(&[(-16.0, -10.0), (16.0, -10.0), (16.0, 10.0), (-16.0, 10.0)]), "#e67e22"),
            ("Token", shapes::polygon(c, 14.0, 6, 0.0), "#95a5a6"),
            ("Keycard", poly(&[(-18.0, -12.0), (18.0, -12.0), (18.0, 12.0), (-18.0, 12.0)]), "#3498db"),
            ("Crystal", poly(&[(0.0, -20.0), (12.0, 0.0), (0.0, 20.0), (-12.0, 0.0)]), "#9b59b6"),
        ],
    )
}

/// World Props: original game/UI marks (no 9-slice).
fn world_props() -> SymbolLibrary {
    solid_icons(
        "World Props",
        [
            (
                "Town",
                poly(&[(-16.0, 14.0), (-16.0, -2.0), (-6.0, -2.0), (-6.0, -14.0), (6.0, -14.0), (6.0, -2.0), (16.0, -2.0), (16.0, 14.0)]),
                "#e67e22",
            ),
            ("Dungeon", poly(&[(-14.0, 16.0), (-14.0, -8.0), (0.0, -18.0), (14.0, -8.0), (14.0, 16.0)]), "#7f8c8d"),
            ("Camp", poly(&[(-16.0, 12.0), (0.0, -18.0), (16.0, 12.0)]), "#27ae60"),
            ("Portal", shapes::ellipse(Rect::new(-12.0, -16.0, 12.0, 16.0)), "#8e44ad"),
            ("Shop", poly(&[(-16.0, 14.0), (-16.0, -4.0), (0.0, -16.0), (16.0, -4.0), (16.0, 14.0)]), "#3498db"),
            (
                "Boss Gate",
                poly(&[(-18.0, 16.0), (-18.0, -6.0), (-8.0, -6.0), (-8.0, -16.0), (8.0, -16.0), (8.0, -6.0), (18.0, -6.0), (18.0, 16.0)]),
                "#c0392b",
            ),
        ],
    )
}

/// Party Roles: original game/UI marks (no 9-slice).
fn party_roles() -> SymbolLibrary {
    let c = Point::ZERO;
    solid_icons(
        "Party Roles",
        [
            ("Tank", poly(&[(0.0, -18.0), (14.0, -8.0), (12.0, 14.0), (0.0, 18.0), (-12.0, 14.0), (-14.0, -8.0)]), "#3498db"),
            (
                "Healer",
                poly(&[
                    (-4.0, -18.0),
                    (4.0, -18.0),
                    (4.0, -4.0),
                    (18.0, -4.0),
                    (18.0, 4.0),
                    (4.0, 4.0),
                    (4.0, 18.0),
                    (-4.0, 18.0),
                    (-4.0, 4.0),
                    (-18.0, 4.0),
                    (-18.0, -4.0),
                    (-4.0, -4.0),
                ]),
                "#2ecc71",
            ),
            ("DPS", poly(&[(-16.0, 12.0), (0.0, -18.0), (16.0, 12.0), (0.0, 4.0)]), "#e74c3c"),
            ("Support", shapes::star(c, 16.0, 7.0, 5, 0.0), "#f1c40f"),
            ("Scout", poly(&[(-14.0, 10.0), (0.0, -16.0), (14.0, 10.0), (0.0, 2.0)]), "#1abc9c"),
            ("Caster", shapes::polygon(c, 16.0, 6, 0.0), "#9b59b6"),
        ],
    )
}

/// Loot Chests: original game/UI marks (no 9-slice).
fn loot_chests() -> SymbolLibrary {
    solid_icons(
        "Loot Chests",
        [
            (
                "Wood Chest",
                poly(&[(-16.0, -6.0), (16.0, -6.0), (16.0, 14.0), (-16.0, 14.0), (-16.0, -6.0), (-16.0, -12.0), (16.0, -12.0), (16.0, -6.0)]),
                "#a0522d",
            ),
            ("Iron Chest", poly(&[(-15.0, -8.0), (15.0, -8.0), (15.0, 14.0), (-15.0, 14.0)]), "#7f8c8d"),
            ("Gold Chest", poly(&[(-15.0, -8.0), (15.0, -8.0), (15.0, 14.0), (-15.0, 14.0)]), "#f1c40f"),
            (
                "Locked Chest",
                poly(&[
                    (-15.0, -4.0),
                    (15.0, -4.0),
                    (15.0, 14.0),
                    (-15.0, 14.0),
                    (-15.0, -4.0),
                    (-4.0, -4.0),
                    (-4.0, -12.0),
                    (4.0, -12.0),
                    (4.0, -4.0),
                ]),
                "#95a5a6",
            ),
            (
                "Open Chest",
                poly(&[(-16.0, 0.0), (16.0, 0.0), (16.0, 14.0), (-16.0, 14.0), (-16.0, 0.0), (-14.0, -14.0), (14.0, -10.0), (16.0, 0.0)]),
                "#e67e22",
            ),
            (
                "Mimic",
                poly(&[
                    (-16.0, -4.0),
                    (16.0, -4.0),
                    (16.0, 14.0),
                    (-16.0, 14.0),
                    (-16.0, -4.0),
                    (-10.0, -4.0),
                    (-6.0, -14.0),
                    (6.0, -14.0),
                    (10.0, -4.0),
                ]),
                "#8e44ad",
            ),
        ],
    )
}

/// Resource Nodes: original game/UI marks (no 9-slice).
fn resource_nodes() -> SymbolLibrary {
    let c = Point::ZERO;
    solid_icons(
        "Resource Nodes",
        [
            ("Ore", shapes::polygon(c, 14.0, 5, 0.0), "#7f8c8d"),
            ("Herb", poly(&[(0.0, 16.0), (-4.0, 4.0), (-14.0, -2.0), (-4.0, -4.0), (0.0, -18.0), (4.0, -4.0), (14.0, -2.0), (4.0, 4.0)]), "#27ae60"),
            ("Wood Log", poly(&[(-18.0, -6.0), (18.0, -6.0), (18.0, 6.0), (-18.0, 6.0)]), "#a0522d"),
            ("Fish", poly(&[(-18.0, 0.0), (-6.0, -10.0), (10.0, -6.0), (18.0, 0.0), (10.0, 6.0), (-6.0, 10.0)]), "#3498db"),
            (
                "Crystal Vein",
                poly(&[(0.0, -18.0), (8.0, -4.0), (16.0, 4.0), (4.0, 4.0), (0.0, 18.0), (-4.0, 4.0), (-16.0, 4.0), (-8.0, -4.0)]),
                "#9b59b6",
            ),
            ("Scrap", poly(&[(-12.0, -8.0), (4.0, -14.0), (14.0, -2.0), (8.0, 12.0), (-10.0, 10.0), (-16.0, 0.0)]), "#95a5a6"),
        ],
    )
}

/// Quest Marks: original game/UI marks (no 9-slice).
fn quest_marks() -> SymbolLibrary {
    let c = Point::ZERO;
    solid_icons(
        "Quest Marks",
        [
            ("New Quest", shapes::star(c, 16.0, 7.0, 4, 0.0), "#f1c40f"),
            ("Active Quest", poly(&[(0.0, -18.0), (8.0, -4.0), (0.0, 16.0), (-8.0, -4.0)]), "#e67e22"),
            ("Turn In", poly(&[(-12.0, -2.0), (0.0, -14.0), (12.0, -2.0), (4.0, -2.0), (4.0, 14.0), (-4.0, 14.0), (-4.0, -2.0)]), "#2ecc71"),
            (
                "Failed Quest",
                poly(&[
                    (-14.0, -14.0),
                    (-8.0, -14.0),
                    (0.0, -2.0),
                    (8.0, -14.0),
                    (14.0, -14.0),
                    (4.0, 0.0),
                    (14.0, 14.0),
                    (8.0, 14.0),
                    (0.0, 2.0),
                    (-8.0, 14.0),
                    (-14.0, 14.0),
                    (-4.0, 0.0),
                ]),
                "#e74c3c",
            ),
            ("Hidden Quest", shapes::ellipse(Rect::new(-10.0, -14.0, 10.0, 10.0)), "#8e44ad"),
            ("Daily", shapes::polygon(c, 15.0, 8, 0.0), "#3498db"),
        ],
    )
}

/// Status Pips: original game/UI marks (no 9-slice).
fn status_pips() -> SymbolLibrary {
    solid_icons(
        "Status Pips",
        [
            ("Poison Pip", shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), "#27ae60"),
            ("Burn Pip", shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), "#e74c3c"),
            ("Stun Pip", shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), "#f1c40f"),
            ("Shield Pip", shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), "#3498db"),
            ("Buff Pip", shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), "#2ecc71"),
            ("Debuff Pip", shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), "#8e44ad"),
        ],
    )
}

/// Vehicle Icons: original game/UI marks (no 9-slice).
fn vehicle_icons() -> SymbolLibrary {
    solid_icons(
        "Vehicle Icons",
        [
            (
                "Cart",
                poly(&[
                    (-16.0, 4.0),
                    (-16.0, -6.0),
                    (12.0, -6.0),
                    (16.0, 0.0),
                    (16.0, 4.0),
                    (10.0, 4.0),
                    (10.0, 10.0),
                    (4.0, 10.0),
                    (4.0, 4.0),
                    (-4.0, 4.0),
                    (-4.0, 10.0),
                    (-10.0, 10.0),
                    (-10.0, 4.0),
                ]),
                "#a0522d",
            ),
            ("Boat", poly(&[(-18.0, 4.0), (-10.0, 14.0), (10.0, 14.0), (18.0, 4.0), (0.0, 4.0), (0.0, -16.0), (-2.0, 4.0)]), "#3498db"),
            ("Airship", poly(&[(-16.0, 0.0), (-8.0, -12.0), (8.0, -12.0), (16.0, 0.0), (8.0, 8.0), (-8.0, 8.0)]), "#9b59b6"),
            (
                "Mount",
                poly(&[(-14.0, 10.0), (-10.0, -4.0), (-2.0, -14.0), (6.0, -8.0), (14.0, 2.0), (10.0, 12.0), (0.0, 6.0), (-8.0, 12.0)]),
                "#e67e22",
            ),
            ("Bike", poly(&[(-16.0, 8.0), (-8.0, -4.0), (4.0, -4.0), (12.0, 8.0), (4.0, 8.0), (0.0, 0.0), (-4.0, 8.0)]), "#7f8c8d"),
            (
                "Elevator",
                poly(&[
                    (-12.0, -16.0),
                    (12.0, -16.0),
                    (12.0, 16.0),
                    (-12.0, 16.0),
                    (-12.0, -16.0),
                    (-8.0, -10.0),
                    (8.0, -10.0),
                    (8.0, 10.0),
                    (-8.0, 10.0),
                    (-8.0, -10.0),
                ]),
                "#95a5a6",
            ),
        ],
    )
}

/// Dialogue UI: original game/UI marks (no 9-slice).
fn dialogue_ui() -> SymbolLibrary {
    solid_icons(
        "Dialogue UI",
        [
            ("Speech", poly(&[(-16.0, -12.0), (16.0, -12.0), (16.0, 6.0), (4.0, 6.0), (0.0, 16.0), (-4.0, 6.0), (-16.0, 6.0)]), "#ecf0f1"),
            ("Whisper", poly(&[(-14.0, -10.0), (14.0, -10.0), (14.0, 4.0), (2.0, 4.0), (0.0, 12.0), (-2.0, 4.0), (-14.0, 4.0)]), "#bdc3c7"),
            ("Shout", poly(&[(-18.0, -14.0), (18.0, -14.0), (18.0, 8.0), (6.0, 8.0), (0.0, 18.0), (-6.0, 8.0), (-18.0, 8.0)]), "#e74c3c"),
            ("Thought", shapes::ellipse(Rect::new(-14.0, -12.0, 14.0, 8.0)), "#85c1e9"),
            ("Choice", poly(&[(-16.0, 0.0), (0.0, -14.0), (16.0, 0.0), (0.0, 14.0)]), "#f1c40f"),
            ("Narration", poly(&[(-18.0, -8.0), (18.0, -8.0), (18.0, 8.0), (-18.0, 8.0)]), "#7f8c8d"),
        ],
    )
}

/// Crafting Stations: original game/UI marks (no 9-slice).
fn crafting_stations() -> SymbolLibrary {
    solid_icons(
        "Crafting Stations",
        [
            ("Anvil", poly(&[(-16.0, 8.0), (-12.0, -4.0), (12.0, -4.0), (16.0, 8.0), (8.0, 8.0), (8.0, 14.0), (-8.0, 14.0), (-8.0, 8.0)]), "#7f8c8d"),
            ("Cauldron", poly(&[(-14.0, -4.0), (-10.0, -12.0), (10.0, -12.0), (14.0, -4.0), (12.0, 12.0), (-12.0, 12.0)]), "#8e44ad"),
            (
                "Loom",
                poly(&[(-16.0, -14.0), (-16.0, 14.0), (-10.0, 14.0), (-10.0, -8.0), (10.0, -8.0), (10.0, 14.0), (16.0, 14.0), (16.0, -14.0)]),
                "#e67e22",
            ),
            (
                "Workbench",
                poly(&[
                    (-18.0, 0.0),
                    (18.0, 0.0),
                    (18.0, 6.0),
                    (14.0, 6.0),
                    (14.0, 14.0),
                    (8.0, 14.0),
                    (8.0, 6.0),
                    (-8.0, 6.0),
                    (-8.0, 14.0),
                    (-14.0, 14.0),
                    (-14.0, 6.0),
                    (-18.0, 6.0),
                ]),
                "#a0522d",
            ),
            (
                "Enchant Table",
                poly(&[(-14.0, 8.0), (-14.0, -4.0), (0.0, -16.0), (14.0, -4.0), (14.0, 8.0), (8.0, 8.0), (8.0, 14.0), (-8.0, 14.0), (-8.0, 8.0)]),
                "#9b59b6",
            ),
            ("Smelter", poly(&[(-12.0, 14.0), (-12.0, -4.0), (-6.0, -14.0), (6.0, -14.0), (12.0, -4.0), (12.0, 14.0)]), "#e74c3c"),
        ],
    )
}

/// Arrow Marks: original game/UI marks (no 9-slice).
fn arrow_marks() -> SymbolLibrary {
    solid_icons(
        "Arrow Marks",
        [
            ("Left Arrow", poly(&[(8.0, -12.0), (-12.0, 0.0), (8.0, 12.0), (8.0, 4.0), (16.0, 4.0), (16.0, -4.0), (8.0, -4.0)]), "#3498db"),
            ("Right Arrow", poly(&[(-8.0, -12.0), (12.0, 0.0), (-8.0, 12.0), (-8.0, 4.0), (-16.0, 4.0), (-16.0, -4.0), (-8.0, -4.0)]), "#3498db"),
            ("Up Arrow", poly(&[(-12.0, 8.0), (0.0, -12.0), (12.0, 8.0), (4.0, 8.0), (4.0, 16.0), (-4.0, 16.0), (-4.0, 8.0)]), "#3498db"),
            ("Down Arrow", poly(&[(-12.0, -8.0), (0.0, 12.0), (12.0, -8.0), (4.0, -8.0), (4.0, -16.0), (-4.0, -16.0), (-4.0, -8.0)]), "#3498db"),
            (
                "Bidirectional",
                poly(&[
                    (-16.0, 0.0),
                    (-6.0, -10.0),
                    (-6.0, -4.0),
                    (6.0, -4.0),
                    (6.0, -10.0),
                    (16.0, 0.0),
                    (6.0, 10.0),
                    (6.0, 4.0),
                    (-6.0, 4.0),
                    (-6.0, 10.0),
                ]),
                "#2ecc71",
            ),
            ("Chevron", poly(&[(-10.0, -14.0), (6.0, 0.0), (-10.0, 14.0), (-4.0, 14.0), (12.0, 0.0), (-4.0, -14.0)]), "#e67e22"),
        ],
    )
}

/// UI Badges: original game/UI marks (no 9-slice).
fn ui_badges() -> SymbolLibrary {
    let c = Point::ZERO;
    solid_icons(
        "UI Badges",
        [
            ("New Badge", shapes::polygon(c, 16.0, 6, 0.0), "#2ecc71"),
            ("Hot Badge", shapes::star(c, 16.0, 7.0, 5, 0.0), "#e74c3c"),
            ("Sale Badge", shapes::polygon(c, 16.0, 8, 0.0), "#e67e22"),
            (
                "Lock Badge",
                poly(&[(-10.0, -2.0), (-10.0, 14.0), (10.0, 14.0), (10.0, -2.0), (6.0, -2.0), (6.0, -10.0), (-6.0, -10.0), (-6.0, -2.0)]),
                "#95a5a6",
            ),
            ("Check Badge", poly(&[(-12.0, 0.0), (-4.0, 10.0), (14.0, -12.0), (8.0, -16.0), (-4.0, 2.0), (-8.0, -4.0)]), "#27ae60"),
            ("Alert Badge", poly(&[(0.0, -16.0), (14.0, 14.0), (-14.0, 14.0)]), "#f1c40f"),
        ],
    )
}

/// Hazard Signs: original game/UI marks (no 9-slice).
/// Trefoil radiation mark: ~60° annular sectors around a centre disc.
fn radiation_mark() -> PathData {
    let mut parts = Vec::new();
    let half = std::f64::consts::PI / 6.0; // 30° each side => 60° blade
    let r_in = 5.0;
    let r_out = 16.0;
    let steps = 10;
    for k in 0..3 {
        let a0 = -std::f64::consts::FRAC_PI_2 + (k as f64) * std::f64::consts::TAU / 3.0;
        let mut pts = Vec::with_capacity((steps + 1) * 2);
        for i in 0..=steps {
            let a = a0 - half + (2.0 * half) * (i as f64) / (steps as f64);
            pts.push(Point::new(r_out * a.cos(), r_out * a.sin()));
        }
        for i in (0..=steps).rev() {
            let a = a0 - half + (2.0 * half) * (i as f64) / (steps as f64);
            pts.push(Point::new(r_in * a.cos(), r_in * a.sin()));
        }
        parts.push(SubPath::polyline(&pts, true));
    }
    let disc: Vec<Point> = (0..12)
        .map(|i| {
            let a = (i as f64) * std::f64::consts::TAU / 12.0;
            Point::new(3.0 * a.cos(), 3.0 * a.sin())
        })
        .collect();
    parts.push(SubPath::polyline(&disc, true));
    PathData::new(parts)
}

/// Biohazard mark: three crescent lobes (annular sectors) plus a centre ring.
fn biohazard_mark() -> PathData {
    let mut parts = Vec::new();
    let steps = 14;
    // Three outer crescents at 120°.
    for k in 0..3 {
        let a0 = -std::f64::consts::FRAC_PI_2 + (k as f64) * std::f64::consts::TAU / 3.0;
        let cx = 6.5 * a0.cos();
        let cy = 6.5 * a0.sin();
        let r_out = 9.0;
        let r_in = 4.0;
        // Open ~126° (open=1.1 rad each side) facing outward so the lobe reads as a crescent, not a disc.
        let open = 1.1;
        let a_start = a0 - open;
        let a_end = a0 + open;
        let mut pts = Vec::with_capacity((steps + 1) * 2);
        for i in 0..=steps {
            let a = a_start + (a_end - a_start) * (i as f64) / (steps as f64);
            pts.push(Point::new(cx + r_out * a.cos(), cy + r_out * a.sin()));
        }
        for i in (0..=steps).rev() {
            let a = a_start + (a_end - a_start) * (i as f64) / (steps as f64);
            pts.push(Point::new(cx + r_in * a.cos(), cy + r_in * a.sin()));
        }
        parts.push(SubPath::polyline(&pts, true));
    }
    // Centre ring (annulus).
    let mut ring = Vec::with_capacity(40);
    let r_out = 3.6;
    let r_in = 1.8;
    for i in 0..=18 {
        let a = (i as f64) * std::f64::consts::TAU / 18.0;
        ring.push(Point::new(r_out * a.cos(), r_out * a.sin()));
    }
    for i in (0..=18).rev() {
        let a = (i as f64) * std::f64::consts::TAU / 18.0;
        ring.push(Point::new(r_in * a.cos(), r_in * a.sin()));
    }
    parts.push(SubPath::polyline(&ring, true));
    PathData::new(parts)
}

fn hazard_signs() -> SymbolLibrary {
    solid_icons(
        "Hazard Signs",
        [
            ("Warning", poly(&[(0.0, -18.0), (16.0, 14.0), (-16.0, 14.0)]), "#f1c40f"),
            ("Danger", poly(&[(-16.0, -16.0), (16.0, -16.0), (16.0, 16.0), (-16.0, 16.0)]), "#e74c3c"),
            ("Radiation", radiation_mark(), "#e67e22"),
            ("Biohazard", biohazard_mark(), "#27ae60"),
            ("Slippery", poly(&[(-16.0, 10.0), (-4.0, -14.0), (4.0, -6.0), (16.0, 10.0), (6.0, 10.0), (0.0, -2.0), (-6.0, 10.0)]), "#3498db"),
            ("Electric", poly(&[(4.0, -18.0), (-8.0, 0.0), (0.0, 0.0), (-4.0, 18.0), (8.0, -2.0), (0.0, -2.0)]), "#f1c40f"),
        ],
    )
}

/// Tool Icons: original game/UI marks (no 9-slice).
fn tool_icons() -> SymbolLibrary {
    solid_icons(
        "Tool Icons",
        [
            (
                "Hammer",
                poly(&[(-6.0, -4.0), (-16.0, -10.0), (-12.0, -16.0), (2.0, -8.0), (4.0, -10.0), (16.0, 6.0), (10.0, 12.0), (-2.0, 0.0), (-4.0, 2.0)]),
                "#95a5a6",
            ),
            (
                "Wrench",
                poly(&[
                    (-14.0, -14.0),
                    (-6.0, -14.0),
                    (-6.0, -6.0),
                    (10.0, 10.0),
                    (14.0, 6.0),
                    (18.0, 14.0),
                    (10.0, 18.0),
                    (6.0, 14.0),
                    (-10.0, -2.0),
                    (-14.0, -2.0),
                ]),
                "#7f8c8d",
            ),
            ("Pickaxe", poly(&[(-16.0, -12.0), (-4.0, -16.0), (2.0, -8.0), (14.0, 12.0), (8.0, 16.0), (-2.0, 0.0), (-12.0, -4.0)]), "#a0522d"),
            ("Axe", poly(&[(-4.0, -18.0), (4.0, -18.0), (4.0, 4.0), (14.0, 0.0), (14.0, 12.0), (4.0, 8.0), (4.0, 18.0), (-4.0, 18.0)]), "#e67e22"),
            ("Fishing Rod", poly(&[(-16.0, 14.0), (-10.0, -16.0), (-4.0, -16.0), (2.0, 8.0), (12.0, 4.0), (14.0, 10.0), (2.0, 14.0)]), "#3498db"),
            ("Torch", poly(&[(-3.0, 18.0), (3.0, 18.0), (3.0, 4.0), (8.0, 2.0), (0.0, -16.0), (-8.0, 2.0), (-3.0, 4.0)]), "#e74c3c"),
        ],
    )
}

fn poly(coords: &[(f64, f64)]) -> PathData {
    let points: Vec<Point> = coords.iter().map(|&(x, y)| Point::new(x, y)).collect();
    PathData::single(SubPath::polyline(&points, true))
}

fn solid_icons<'a>(name: &str, icons: impl IntoIterator<Item = (&'a str, PathData, &'a str)>) -> SymbolLibrary {
    let mut doc = Document::new(100.0, 100.0);
    for (sym_name, path, hex) in icons {
        let fill = Color::from_hex(hex).unwrap_or(Color::BLACK);
        let edge = fill.lerp(&Color::BLACK, 0.35);
        let id = doc.alloc_id();
        let art = Node::path(id, path, Appearance::basic(Paint::solid(fill), Paint::solid(edge), 1.25));
        let Ok((art, size, _)) = normalize(art) else { continue };
        doc.symbols.push(Symbol { dynamic: false, name: sym_name.into(), art: Arc::new(art) });
        set_natural_size(&mut doc, sym_name, Some(size));
    }
    doc.title = name.into();
    SymbolLibrary { name: name.into(), doc }
}

fn builtin_info(b: &BuiltinSymbolLibrary) -> LibraryInfo {
    LibraryInfo { id: b.id.into(), name: b.name.into(), category: "builtIn" }
}

/// Every symbol library, in menu order: built-in, User Defined, loaded.
pub fn libraries(s: &Session) -> Vec<LibraryInfo> {
    BUILTIN.iter().map(builtin_info).chain(s.symbol_libraries.infos().cloned()).collect()
}

/// Library `key` (an id, or a name in any case) with its info.
pub fn library(s: &Session, key: &str) -> Option<(LibraryInfo, Arc<SymbolLibrary>)> {
    if let Some(found) = s.symbol_libraries.get(key) {
        return Some(found);
    }
    if let Some(found) = concealed_library_id(s, key).and_then(|id| s.symbol_libraries.get(&id)) {
        return Some(found);
    }
    if let Some(b) = BUILTIN.iter().find(|b| b.id == key) {
        return Some((builtin_info(b), builtin_library(key)?));
    }
    let id = libraries(s).into_iter().find(|l| l.name.eq_ignore_ascii_case(key))?.id;
    library(s, &id)
}

fn library_param(s: &Session, p: &Value, cmd: &str) -> Result<(LibraryInfo, Arc<SymbolLibrary>)> {
    let key = str_param(p, "library").ok_or_else(|| bad(cmd, "missing `library` (see symbol.libraries)"))?;
    library(s, key).ok_or_else(|| bad(cmd, format!("no symbol library `{key}` (see symbol.libraries)")))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    s.symbol_libraries.rescan();
    let concealed = concealed_library_ids(s, []);
    let libs: Vec<Value> = libraries(s)
        .into_iter()
        .map(|l| {
            let count = library(s, &l.id).map_or(0, |(_, lib)| lib.len());
            let (id, path) = (shown_id(&concealed, &l.id), s.symbol_libraries.shown_path(&l.id));
            json!({"id": id, "name": l.name, "category": l.category, "count": count, "path": path})
        })
        .collect();
    Ok(json!({ "libraries": libs, "userFolder": s.symbol_libraries.shown_user_dir() }))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let (info, lib) = library_param(s, p, "symbol.library")?;
    let d = &lib.doc;
    let symbols: Vec<Value> = d
        .symbols
        .iter()
        .map(|sym| {
            let (w, h) = natural_size(d, &sym.name);
            json!({"name": sym.name, "size": [w, h], "registration": d.symbol_registration(&sym.name).0, "exportType": d.symbol_export_type(&sym.name).id()})
        })
        .collect();
    Ok(json!({"id": shown_library_id(s, &info.id), "name": info.name, "category": info.category, "symbols": symbols}))
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.addFromLibrary";
    let (info, lib) = library_param(s, p, C)?;
    let mut names = recorded_names(p, C)?;
    names.extend(super::recorded_text(p, "name", C)?.map(str::to_string));
    if let Some(n) = names.iter().find(|n| lib.symbol(n).is_none()) {
        return Err(bad(C, format!("no symbol `{n}` in `{}`", lib.name)));
    }
    let mut picked: Vec<String> = if names.is_empty() { lib.doc.symbols.iter().map(|s| s.name.clone()).collect() } else { names };
    // Each once, in the order asked for.
    let mut seen = HashSet::new();
    picked.retain(|n| seen.insert(n.clone()));
    let place = recorded_switch_or(p, "place", false, C)?;
    if place && picked.is_empty() {
        return Err(bad(C, format!("`{}` has no symbols to place", lib.name)));
    }
    let choices = SwatchChoices::parse(C, p)?;
    let clip = Clipboard::gather(&lib.doc, picked.iter().map(|n| instance(n)).collect());
    let st = s.doc()?;
    let before: HashSet<String> = st.doc.symbols.iter().map(|s| s.name.clone()).collect();
    // A library symbol's name in the document: its own, or the one the import gave it.
    let target = |renamed: &[Value], n: &str| -> String {
        let to = renamed.iter().find(|r| r["kind"] == "symbol" && r["from"] == n).and_then(|r| r["to"].as_str());
        to.unwrap_or(n).to_string()
    };
    // Where the symbols land, worked out on a copy: nothing to add and nothing to place is no edit.
    let mut probe = (*st.doc).clone();
    let imported = clip.try_import_into(&mut probe, &choices, false)?;
    let doc_names: Vec<String> = picked.iter().map(|n| target(&imported.renamed, n)).collect();
    let centre = st.doc.artboards.first().map(|a| a.rect.center()).unwrap_or(Point::ZERO);
    let at = if place { Some(Point::new(number_or(p, "x", centre.x, C)?, number_or(p, "y", centre.y, C)?)) } else { None };
    let spot = if place { Some(Placement::of(s)?) } else { None };
    let mut out = json!({ "library": shown_library_id(s, &info.id) });
    if imported.added > 0 {
        Imported::warn(s.symbol_libraries.notes(&info.id), &mut out);
    }
    if imported.added > 0 || place {
        let placed = s.edit("Add to Symbols", |d, sel| {
            let imported = clip.import_into(d, &choices, false)?;
            Imported::warn(&imported.warnings, &mut out);
            // Every symbol brought in (nested ones too) takes its Symbol Options along.
            for sym in &clip.symbols {
                let to = target(&imported.renamed, &sym.name);
                if !before.contains(&to) {
                    copy_options(&lib.doc, &sym.name, d, &to);
                }
            }
            let Some(first) = doc_names.first() else { return Ok(None) };
            d.unknown.insert(CURRENT_SYMBOL.into(), json!(first));
            let (Some(at), Some(spot)) = (at, &spot) else { return Ok(None) };
            let xf = place_xf(at, natural_size(d, first), d.symbol_registration(first));
            let id = d.alloc_id();
            spot.insert(d, Node::new(id, NodeKind::SymbolInstance { symbol: first.clone(), xf }))?;
            sel.set([id]);
            Ok(Some(id))
        })?;
        if let Some(id) = placed {
            out["placed"] = json!(id.0);
        }
    } else if let Some(first) = doc_names.first() {
        s.execute("symbol.setCurrent", &json!({ "name": first }))?;
    }
    let (added, existing): (Vec<&String>, Vec<&String>) = doc_names.iter().partition(|n| !before.contains(*n));
    out["names"] = json!(doc_names);
    out["added"] = json!(added);
    out["existing"] = json!(existing);
    Ok(out)
}

/// `symbol.placeFromDocument`: an instance of symbol `name` of the open document `sourceDocument`
/// placed in the active document, with the symbol and the resources it uses added as a drop of
/// art from that document adds them, in one undo step. The source document is not changed.
fn place_from_document(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.placeFromDocument";
    let uid = u64_req(p, "sourceDocument", C)?;
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?;
    let st = s.doc()?;
    let centre = st.doc.artboards.first().map(|a| a.rect.center()).unwrap_or(Point::ZERO);
    let at = Point::new(number_or(p, "x", centre.x, C)?, number_or(p, "y", centre.y, C)?);
    let spot = Placement::of(s)?;
    let same = uid == st.uid;
    let src = s.documents().iter().find(|d| d.uid == uid).map(|d| Arc::clone(&d.doc));
    let src = src.ok_or_else(|| bad(C, "the document the symbol came from is no longer open"))?;
    if !src.symbols.iter().any(|sym| sym.name == name) {
        return Err(bad(C, format!("no symbol named `{name}` in the document it came from")));
    }
    let name = src.base_symbol(name);
    // A symbol of the active document itself is placed as it is.
    let clip = (!same).then(|| Clipboard::gather(&src, vec![instance(name)]));
    // The source's colors are kept even where the active document has swatches of the same names.
    let choices = SwatchChoices::parse(C, &json!({"swatchConflict": "add"}))?;
    let mut warnings = vec![];
    let (id, placed) = s.edit("Place Symbol Instance", |d, sel| {
        let placed = match &clip {
            // Each symbol added takes its Symbol Options along.
            Some(clip) => {
                let mut imported = clip.import_into(d, &choices, false)?;
                warnings.append(&mut imported.warnings);
                let renamed = imported.renamed.iter().find(|r| r["kind"] == "symbol" && r["from"] == name).and_then(|r| r["to"].as_str());
                renamed.unwrap_or(name).to_string()
            }
            None => name.to_string(),
        };
        let xf = place_xf(at, natural_size(d, &placed), d.symbol_registration(&placed));
        let id = d.alloc_id();
        spot.insert(d, Node::new(id, NodeKind::SymbolInstance { symbol: placed.clone(), xf }))?;
        sel.set([id]);
        Ok((id, placed))
    })?;
    let mut out = json!({ "id": id.0, "name": placed });
    Imported::warn(&warnings, &mut out);
    Ok(out)
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.saveLibrary";
    let st = s.doc()?;
    let name = super::trimmed_param(p, "name", C)?.map_or_else(|| st.save_stem(), str::to_string);
    let lib = SymbolLibrary::from_document(&st.doc, &recorded_names(p, C)?, name).map_err(|e| bad(C, e))?;
    if lib.is_empty() {
        return Err(bad(C, "the document has no symbols to save"));
    }
    let mut out = json!({ "count": lib.len() });
    let bytes = encoded(&lib, C)?;
    let files = super::fileio::DataFiles::of(s, C);
    s.symbol_libraries.write(p, &lib.name, SYMBOLS_EXT, FileData::Binary(bytes), &mut out, &files)?;
    Ok(out)
}

/// The bytes of a file holding library `lib`, for command `cmd`.
fn encoded(lib: &SymbolLibrary, cmd: &str) -> Result<Vec<u8>> {
    let doc = super::links::with_previews_apart(&lib.doc);
    vectorcraft_format::save_with(&doc, &vectorcraft_format::SaveOptions::for_doc(&doc)).map_err(|e| bad(cmd, e.to_string()))
}

fn load(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.loadLibrary";
    let mut warnings = vec![];
    let (info, lib) = s.symbol_libraries.load(p, C, |held, file| {
        let mut loaded = super::fileio::load_library_document(file, held, p, C)?;
        if loaded.preview_only {
            return Err(bad(C, "only this Affinity file's embedded preview could be read; use File › Open to see it with its warning"));
        }
        warnings = loaded.take_library_notes();
        SymbolLibrary::from_document(&loaded.doc, &[], stem(file).to_string()).map_err(|e| bad(C, e))
    })?;
    Ok(json!({"library": shown_library_id(s, &info.id), "name": info.name, "count": lib.len(), "warnings": warnings}))
}
