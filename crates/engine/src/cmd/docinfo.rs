//! Document Info panel data, its categories and the text report (Document Info › Save…, File →
//! Package), and Object → Make Pixel Perfect.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use craft_geom::{Affine, Rect};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{ColorMode, Document, Node, NodeId, NodeKind, RepeatKind, RepeatSpec};
use vectorcraft_text::embed::Embedding;

use super::{CommandSpec, Result, Session, bad, bool_or, cmd, has_doc, has_selection, str_param, targets};

mod held_gradients;

use held_gradients::HeldGradients;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "document.info",
            "Document Info",
            ["Window", "Document Info"],
            None,
            "{selectionOnly?, category?: document|objects|graphicStyles|brushes|spotColors|patterns|gradients|symbols|fonts|fontDetails|linkedImages|embeddedImages|repeats (only that one in sections and the text), pathArea?: bool (default true; false skips the paths' area pass, as a category other than objects does), format?: \"text\" (→ {text}: the report Document Info › Save… and Package write)} → {document: {…, units (English), unitId: the units' Preferences › Units id (points, millimeters, feetInches, …), rasterEffectsPpi, transparency: {gridSize: small|medium|large, gridColors: [#rrggbb, #rrggbb], gridColorsName (a preset's name or Custom), simulatePaper, flattenerPreset} (File › Document Setup's transparency settings, which the document category lists), selectedArtboards: [{index, name, width, height, x, y}] (while the Artboard tool is the current tool, the artboards it has selected, in the document's units, x and y those of the top-left corner from the ruler origin of its active artboard, which the document category lists after the artboards; else empty)}, objects: {paths, compoundPaths, groups, …}, pathLength: pt (the paths' total length, compound paths' included, guides left out), pathArea: pt² (the paths' total area, compound paths' included, guides left out; null unless the request covers the Objects category (no category, or objects) and pathArea? is not false: the area pass normalizes every closed path's geometry, so a caller showing another category can skip it), fonts (the type in opacity masks and in the art of symbols, patterns and graph designs included; with selectionOnly: the selected type's), fontUses: [{font, type: truetype|opentype|unknown, uses}] (each font of fonts, in order: truetype or opentype by the outlines (glyf, or CFF or CFF2) of the face its type is drawn in, unknown for a font not installed in the family and style it names; uses: the text objects set in it, each once however many of its runs use the font, the type in a mask or in a symbol's, pattern's or graph design's art once however many objects show it; the fonts category's rows give them as `TrueType; 2 uses`), fontDetails: [{font, match: exact|style|missingWithFallback|missing, family, style, file, embedding: allowed|editing|previewPrint|forbidden|null}] (each font of fonts, in order: how it was found, the face shown (null when none), that face's file name (null for a built-in face) and what its license allows), images, imageObjects: [{name, width, height, linked, file, format, effectivePpi, memoryBytes, storedBytes}] (the image objects in the order Linked Images and Embedded Images list them; file: what a linked image's row shows, null for an embedded one; format: a linked image's file format by its extension, else the format of the pixels the document holds, null when unknown; effectivePpi: [x, y] pixels per inch at the size it is placed at, a distorted image measured at its middle, null when it has no area; memoryBytes: for an embedded image width × height × 4, the bytes of the 8-bit RGBA pixels it is drawn from, else null; storedBytes: for an embedded image the bytes of the encoded image the document holds, else null; a Linked Images row gives the format, the size, the resolution and the file (`PNG; 1200 × 800 px; 150 ppi — /art/photo.png`), an Embedded Images row the format, the size and the memory (`PNG; 1200 × 800 px; estimated memory 3.7 MiB`)), swatches, graphicStyleNames (with selectionOnly: the styles the selected objects are linked to), brushNames (the brushes the art's drawn strokes use, each once; with selectionOnly: those the selected objects' strokes use), brushes: [{name, type: calligraphic|scatter|art|pattern|bristle|null}] (those brushes with their types; null: not in the Brushes panel), panelBrushNames (the Brushes panel's brushes), repeatObjects: [{id, name, type: radial|grid|mirror, instances, rows?, cols?}] (the Repeat objects, those in groups and other repeats included; with selectionOnly: those in the selection), spotObjects: [{id, name, spotColors}] (the objects filled or stroked with a spot color swatch, as a solid color or in the stops of a gradient that color a part of it above opacity 0 (a stop at opacity 0 counts only where it mixes with a stop above opacity 0 over a stretch of some width), at a tint above 0, and grayscale images colorized with one, each once, by the rules patternObjects follows, with the spot colors they use; Registration and process colors are not spot colors; objects.spots counts them), spotColorNames and spotColors (the spot colors those objects use), patternObjects: [{id, name, patterns}] (the objects filled or stroked with a pattern, each once, those in groups and type whose drawn characters use one included, hidden fills and strokes, fills and strokes at an opacity of 0, strokes with no width, guides, compound path members' own fills and strokes, images' fills and strokes without a shape and characters that draw nothing left out, with the patterns they use, which objects.patterns counts; with selectionOnly: those in the selection), patternNames (the patterns those objects use), gradientObjects: [{id, name, gradients, kinds}] (the objects filled or stroked with a gradient, by the same rules, a gradient that draws nothing left out (a freeform gradient with points of its own, all at an opacity of 0, or any other gradient with stops of which none colors a part of it above opacity 0; one with neither points nor stops is listed), and the objects that contain such a gradient in their opacity mask, unless the mask is disabled, or in the art of a symbol they show, as an instance or inline in type, nested symbols included and each instance with its own changes to the art, except masks and symbols that do not draw (inside a compound path or compound shape, on a clipping path without paint or on a Repeater's boundary) and the fills and strokes of symbol art a Repeater paints in a sampled color, whose opacity masks and inline graphics still count; gradient meshes and the gradients that effects draw are not listed; with the gradients they use: a linked gradient swatch's name, else its kind's name, such as Linear gradient; kinds gives each one's kind, linear|radial|conic|diamond|freeform, when it is named by its kind, else null; objects.gradients counts them), gradientNames (the gradients those objects use), …, sections: [{id, title, rows: [[label, value]]}] (the panel's categories; fontDetails: each font's file and whether its license lets it be embedded)}. An image linked to a file outside the automation read roots has link null, and its Linked Images row names the file alone. brushNames, brushes, spotObjects, patternObjects and gradientObjects leave out hidden objects, objects at an opacity of 0 and the objects inside a hidden group or layer or one at an opacity of 0 (with selectionOnly too), their characters' paints and colorized images included; objects still counts them as paths, groups and the other kinds. A fill that Don't Fill Open Paths hides counts as a hidden one",
            has_doc,
            info
        ),
        cmd!(
            "object.makePixelPerfect",
            "Make Pixel Perfect",
            ["Object"],
            None,
            "{ids?|id?} snap each object's edges to the pixel grid (odd stroke weights on half pixels) and round stroke weights",
            has_selection,
            pixel_perfect
        ),
    ]
}

/// Document Info's categories: (id, title), in the order the panel and the report show them.
pub const CATEGORIES: [(&str, &str); 13] = [
    ("document", "Document"),
    ("objects", "Objects"),
    ("graphicStyles", "Graphic Styles"),
    ("brushes", "Brushes"),
    ("spotColors", "Spot Color Objects"),
    ("patterns", "Pattern Objects"),
    ("gradients", "Gradient Objects"),
    ("symbols", "Symbols"),
    ("fonts", "Fonts"),
    ("fontDetails", "Font Details"),
    ("linkedImages", "Linked Images"),
    ("embeddedImages", "Embedded Images"),
    ("repeats", "Repeat Objects"),
];

/// The object counts of `document.info` and their labels.
pub const OBJECT_LABELS: [(&str, &str); 19] = [
    ("paths", "Paths"),
    ("compoundPaths", "Compound Paths"),
    ("groups", "Groups"),
    ("clipGroups", "Clipping Masks"),
    ("textObjects", "Text Objects"),
    ("images", "Images"),
    ("placedDocuments", "Placed Documents"),
    ("symbolInstances", "Symbol Instances"),
    ("gradients", "Gradient Objects"),
    ("patterns", "Pattern Objects"),
    ("spots", "Spot Color Objects"),
    ("meshes", "Gradient Meshes"),
    ("blends", "Blends"),
    ("envelopes", "Envelopes"),
    ("repeats", "Repeats"),
    ("intertwines", "Intertwine Groups"),
    ("opacityMasks", "Opacity Masks"),
    ("liveEffects", "Objects with Effects"),
    ("guides", "Guides"),
];

/// One category of Document Info: its id, title and `(label, value)` rows (a list item has an
/// empty value).
pub struct Section {
    pub id: &'static str,
    pub title: &'static str,
    pub rows: Vec<(String, String)>,
}

/// What a font's `fsType` lets a copy of it do, read as exports read it ([`Embedding`]): the
/// most permissive usage bit wins, and bitmap-only fonts may not be embedded.
pub fn embedding_label(fs_type: u16) -> &'static str {
    match embedding_id(fs_type) {
        "forbidden" => "embedding not allowed",
        "editing" => "embedding for editing",
        "previewPrint" => "embedding for preview and print",
        _ => "embedding allowed",
    }
}

/// [`embedding_label`] as the `embedding` value of a `fontDetails` entry: `forbidden`, `editing`,
/// `previewPrint` or `allowed`.
pub fn embedding_id(fs_type: u16) -> &'static str {
    if Embedding::from_fs_type(fs_type) == Embedding::Forbidden {
        "forbidden"
    } else if fs_type & 0x0008 != 0 {
        "editing"
    } else if fs_type & 0x0004 != 0 {
        "previewPrint"
    } else {
        "allowed"
    }
}

/// A font as Font Details lists it: its `fontDetails` entry and its row. The row gives the file
/// the font is drawn from (`built in` for a face with no file) and whether its license lets it be
/// embedded; for a style the family lacks, the face shown in its place; for a font that is not
/// installed, the face shown instead, or `missing`. The entry holds the same facts as values
/// (`match`: `exact`, `style`, `missingWithFallback` or `missing`), so the panel can show them in
/// the interface language.
fn font_detail(used: &super::fonts::UsedFont) -> (Value, (String, String)) {
    let db = vectorcraft_text::FontDb::global();
    let (family, style, version) = used;
    let label = super::fonts::font_label(used);
    // Found by any of its names (in the version the type names); a style the family lacks shows in
    // another.
    let resolved = db.resolve(family, style).map(|(f, m)| (db.face_version(family, style, version.as_deref()).unwrap_or(f), m));
    let (entry, detail) = match resolved {
        Some((f, m)) if m != vectorcraft_text::FontMatch::Missing => {
            let file = f.path().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let found = format!("{}; {}", file.as_deref().unwrap_or("built in"), embedding_label(f.fs_type()));
            let substituted = m == vectorcraft_text::FontMatch::Style;
            let entry = json!({
                "font": label,
                "match": if substituted { "style" } else { "exact" },
                "family": f.family,
                "style": f.style,
                "file": file,
                "embedding": embedding_id(f.fs_type()),
            });
            (entry, if substituted { format!("substituted: shown in {} {} ({found})", f.family, f.style) } else { found })
        }
        Some((f, _)) => (
            json!({ "font": label, "match": "missingWithFallback", "family": f.family, "style": f.style, "file": null, "embedding": null }),
            format!("missing: shown in {} {}", f.family, f.style),
        ),
        None => (json!({ "font": label, "match": "missing", "family": null, "style": null, "file": null, "embedding": null }), "missing".into()),
    };
    (entry, (label, detail))
}

/// The type of a font as Fonts lists it: `truetype` or `opentype` by the outlines of the face the
/// type is drawn in (in the version the type names), `unknown` for a font that is not installed in
/// the family and style it names, or whose face holds neither kind of outline.
fn font_type(used: &super::fonts::UsedFont) -> &'static str {
    let db = vectorcraft_text::FontDb::global();
    let (family, style, version) = used;
    match db.resolve(family, style) {
        Some((f, vectorcraft_text::FontMatch::Exact)) => match db.face_version(family, style, version.as_deref()).unwrap_or(f).outline_format() {
            Some(vectorcraft_text::OutlineFormat::TrueType) => "truetype",
            Some(vectorcraft_text::OutlineFormat::Cff) => "opentype",
            None => "unknown",
        },
        _ => "unknown",
    }
}

/// A font as Fonts lists it: its `fontUses` entry and its row, which gives the font's type and its
/// number of uses (`uses`: the text objects set in it).
fn font_use(used: &super::fonts::UsedFont, uses: usize) -> (Value, (String, String)) {
    let label = super::fonts::font_label(used);
    let kind = font_type(used);
    let name = match kind {
        "truetype" => "TrueType",
        "opentype" => "OpenType",
        _ => "unknown type",
    };
    let count = if uses == 1 { "1 use".to_string() } else { format!("{uses} uses") };
    (json!({ "font": label, "type": kind, "uses": uses }), (label, format!("{name}; {count}")))
}

/// Counts text object `t` once for each font its runs are drawn in, a composite font's parts in
/// place of its name ([`super::fonts::run_fonts`]).
fn count_fonts(fonts: &mut BTreeMap<super::fonts::UsedFont, usize>, t: &vectorcraft_doc::TextObject) {
    let own: BTreeSet<super::fonts::UsedFont> = t.runs.iter().flat_map(super::fonts::run_fonts).collect();
    for font in own {
        *fonts.entry(font).or_default() += 1;
    }
}

/// An image object as Linked Images or Embedded Images lists it.
struct ImageRow {
    name: String,
    width: u32,
    height: u32,
    /// What a linked image's row names: its file's path, or the file's name alone when the request
    /// may not read it. `None` for an embedded image.
    file: Option<String>,
    /// The image's format ([`image_format`]); `None` when it is not known.
    format: Option<&'static str>,
    /// The pixels per inch across and down at the size the image is placed at; `None` when its
    /// transform flattens it.
    ppi: Option<[f64; 2]>,
    /// For an embedded image, the bytes its pixels take when drawn (8-bit RGBA: width × height × 4).
    memory: Option<u64>,
    /// For an embedded image, the bytes of the encoded image the document holds.
    stored: Option<u64>,
}

impl ImageRow {
    /// Image object `n` (image `im`) of `d`, `file` the row value of its link.
    fn of(d: &Document, n: &Node, im: &vectorcraft_doc::ImageObject, file: Option<String>) -> Self {
        let name = im.link.as_ref().map_or_else(|| n.display_name(), |l| l.name().to_string());
        // A distorted image is measured at its middle, as `image.info` measures it.
        let xf = vectorcraft_doc::image_quad::nearest_affine(n).unwrap_or(im.xf);
        let ppi = super::place::effective_ppi(xf);
        // An image with no pixels across or down has no area, and so does one whose transform lays
        // both pixel axes on one line. The determinant is compared with the product of the two
        // axes' lengths, at any scale.
        let [xx, xy, yx, yy, ..] = xf.as_coeffs();
        let has_area = im.width > 0 && im.height > 0 && xf.determinant().abs() > 1e-9 * xx.hypot(xy) * yx.hypot(yy);
        let embedded = im.link.is_none();
        let memory = || u64::from(im.width).checked_mul(u64::from(im.height))?.checked_mul(4);
        Self {
            name,
            width: im.width,
            height: im.height,
            file,
            format: image_format(d, im),
            ppi: (has_area && ppi.iter().all(|v| *v > 0.0 && v.is_finite())).then_some(ppi),
            memory: if embedded { memory() } else { None },
            stored: if embedded { d.images.get(&im.key).map(|b| b.bytes.len() as u64) } else { None },
        }
    }

    /// The row's value: the format, the size in pixels, and for a linked image its resolution and
    /// file, for an embedded one the memory its pixels take.
    fn value(&self) -> String {
        let format = self.format.unwrap_or("Unknown format");
        let size = format!("{} × {} px", self.width, self.height);
        match &self.file {
            Some(file) => {
                let ppi = match self.ppi {
                    Some([x, y]) if ppi_number(x) == ppi_number(y) => format!("{} ppi", ppi_number(x)),
                    Some([x, y]) => format!("{} × {} ppi", ppi_number(x), ppi_number(y)),
                    None => "resolution unavailable".into(),
                };
                format!("{format}; {size}; {ppi} — {file}")
            }
            None => {
                let memory = self.memory.map_or_else(|| "memory unavailable".to_string(), |b| format!("estimated memory {}", byte_size(b)));
                format!("{format}; {size}; {memory}")
            }
        }
    }

    /// The row's `imageObjects` entry.
    fn entry(&self) -> Value {
        json!({
            "name": self.name,
            "width": self.width,
            "height": self.height,
            "linked": self.file.is_some(),
            "file": self.file,
            "format": self.format,
            "effectivePpi": self.ppi,
            "memoryBytes": self.memory,
            "storedBytes": self.stored,
        })
    }
}

/// The format of image `im` of `d`, as the Links panel names it: for a linked image its file's, by
/// its extension (DCS for a separated one), else the type of the pixels the document holds for it;
/// `None` when neither names a known format.
fn image_format(d: &Document, im: &vectorcraft_doc::ImageObject) -> Option<&'static str> {
    use super::fileio;
    if im.link.is_some() && d.images.get(&im.key).is_some_and(|b| b.is_separated() && !b.is_psd_separated()) {
        return Some("DCS");
    }
    im.link
        .as_ref()
        .and_then(|l| fileio::format_for_name(l.name()).or_else(|| fileio::readable_format_for_name(l.name())))
        .or_else(|| d.images.get(&im.key).and_then(|b| fileio::FORMATS.iter().find(|f| f.raster && f.mime == b.mime)))
        .map(|f| f.label)
}

/// A resolution as Document Info shows it: rounded to a tenth (below 1, to a hundredth), without a
/// trailing `.0`.
pub fn ppi_number(ppi: f64) -> String {
    let k = if ppi.abs() < 1.0 { 100.0 } else { 10.0 };
    format!("{}", (ppi * k).round() / k)
}

/// A number of bytes as Document Info shows it: in B below 1 KiB, else in KiB, MiB or GiB rounded
/// to a tenth.
pub fn byte_size(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 1023.96 KiB is shown as 1 MiB rather than as 1024 KiB.
    while v >= 1023.95 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    format!("{} {}", (v * 10.0).round() / 10.0, UNITS[unit])
}

/// A Repeat object as Document Info lists it: its `repeatObjects` entry, and its row, which gives
/// its name and then its kind with the number of instances it draws (for a grid, its rows and
/// columns, followed by the number it draws when that is fewer).
fn repeat_entry(d: &Document, n: &Node, spec: &RepeatSpec) -> (Value, (String, String)) {
    let name = n.display_name();
    let count = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    let instances = spec.instances(Some(d));
    let mut entry = json!({ "id": n.id.0, "name": name, "instances": instances });
    let kind = &spec.kind;
    let detail = match kind {
        RepeatKind::Radial { .. } => {
            entry["type"] = json!("radial");
            count(instances, "instance", "instances")
        }
        RepeatKind::Mirror { .. } => {
            entry["type"] = json!("mirror");
            count(instances, "instance", "instances")
        }
        RepeatKind::Repeater(_) => {
            entry["type"] = json!("repeater");
            count(instances, "copy", "copies")
        }
        RepeatKind::Grid { rows, cols, .. } => {
            // `repeat_transforms` clamps the rows and columns the same way.
            let (rows, cols) = ((*rows).clamp(1, 500), (*cols).clamp(1, 500));
            entry["type"] = json!("grid");
            entry["rows"] = json!(rows);
            entry["cols"] = json!(cols);
            let grid = format!("{} × {}", count(rows as usize, "row", "rows"), count(cols as usize, "column", "columns"));
            if instances < (rows * cols) as usize { format!("{grid}, {}", count(instances, "instance", "instances")) } else { grid }
        }
    };
    (entry, (name, format!("{}, {detail}", kind.label())))
}

/// The artboards the Artboard tool has selected while it is the current tool, in artboard order,
/// with the index of its active artboard; none with another tool or when it has none of the
/// document's artboards selected. Indices the document does not have are left out.
fn artboard_tool_selection(s: &Session) -> Option<(Vec<usize>, usize)> {
    if s.tool_id() != "artboard" {
        return None;
    }
    let n = s.active().map_or(0, |d| d.doc.artboards.len());
    let t = s.tool_options_of("artboard");
    let index = |v: &Value| v.as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| *i < n);
    let mut picked: Vec<usize> = t["selected"].as_array().into_iter().flatten().filter_map(index).collect();
    picked.sort_unstable();
    picked.dedup();
    let first = *picked.first()?;
    let active = index(&t["active"]).filter(|a| picked.contains(a)).unwrap_or(first);
    Some((picked, active))
}

/// The artboards `picked` as Document Info › Document lists them while the Artboard tool is the
/// current tool: their `selectedArtboards` entries (in the document's units), and for each its
/// rows: its name, width, height and the X and Y of its top-left corner from the ruler origin of
/// artboard `active`.
fn selected_artboard_rows(d: &Document, picked: &[usize], active: usize) -> (Vec<Value>, Vec<(String, String)>) {
    let (u, per) = (d.units, d.units.points());
    let origin = d.ruler_origin_for(active);
    let mut entries = vec![];
    let mut rows = vec![];
    for &i in picked {
        let Some(a) = d.artboards.get(i) else { continue };
        let (w, h, x, y) = (a.rect.width(), a.rect.height(), a.rect.x0 - origin.x, a.rect.y0 - origin.y);
        entries.push(json!({ "index": i, "name": a.name, "width": w / per, "height": h / per, "x": x / per, "y": y / per }));
        rows.extend([
            ("Artboard".to_string(), a.name.clone()),
            ("Width".into(), u.format(w)),
            ("Height".into(), u.format(h)),
            ("X".into(), u.format(x)),
            ("Y".into(), u.format(y)),
        ]);
    }
    (entries, rows)
}

/// The Document Info categories of `d` (only `category` when given) from `info` (what
/// `document.info` reports), the rows of the artboards the Artboard tool has selected, the rows of
/// its fonts and their Font Details rows, its image objects, the rows of the brushes its art uses,
/// the rows of its Repeat objects and the rows of its objects filled or stroked with a spot color,
/// with a pattern and with a gradient.
#[allow(clippy::too_many_arguments)]
fn sections(
    d: &Document,
    info: &Value,
    selected_artboards: &[(String, String)],
    fonts: &[(String, String)],
    font_details: &[(String, String)],
    images: &[ImageRow],
    brushes: &[(String, String)],
    repeats: &[(String, String)],
    spot_objects: &[(String, String)],
    pattern_objects: &[(String, String)],
    gradient_objects: &[(String, String)],
    category: Option<&str>,
) -> Vec<Section> {
    let names = |k: &str| -> Vec<(String, String)> {
        info[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(|n| (n.to_string(), String::new())).collect()
    };
    let u = d.units;
    CATEGORIES
        .iter()
        .filter(|(id, _)| category.is_none_or(|c| c == *id))
        .map(|&(id, title)| {
            let rows = match id {
                "document" => {
                    let mut rows = vec![
                        ("Name".to_string(), info["document"]["name"].as_str().unwrap_or_default().to_string()),
                        ("Color Mode".into(), info["document"]["colorMode"].as_str().unwrap_or_default().into()),
                        ("Units".into(), u.label().into()),
                        ("Artboards".into(), d.artboards.len().to_string()),
                    ];
                    rows.extend(
                        d.artboards.iter().map(|a| (a.name.clone(), format!("{} × {}", u.format(a.rect.width()), u.format(a.rect.height())))),
                    );
                    rows.extend(selected_artboards.iter().cloned());
                    rows.push(("Raster Effects".into(), format!("{} ppi", d.raster_effects_ppi)));
                    let setup = &d.setup;
                    let colors = match setup.grid_colors_name() {
                        "Custom" => setup.grid_colors.map(|c| c.to_hex()).join(", "),
                        name => name.to_string(),
                    };
                    rows.extend([
                        ("Grid Size".to_string(), setup.grid_size.label().to_string()),
                        ("Grid Colors".into(), colors),
                        ("Simulate Colored Paper".into(), if setup.simulate_paper { "On" } else { "Off" }.into()),
                        ("Flattener Preset".into(), setup.flattener().to_string()),
                    ]);
                    let counts = [
                        ("Swatches", "swatches"),
                        ("Character Styles", "characterStyles"),
                        ("Paragraph Styles", "paragraphStyles"),
                        ("Pattern Swatches", "patterns"),
                    ];
                    rows.extend(counts.map(|(label, k)| (label.to_string(), info[k].to_string())));
                    rows
                }
                "objects" => {
                    let mut rows: Vec<(String, String)> =
                        OBJECT_LABELS.iter().filter_map(|(k, label)| Some((label.to_string(), info["objects"][k].as_u64()?.to_string()))).collect();
                    // The paths' total length, in the document's units, right after their count.
                    if let Some(at) = rows.iter().position(|(label, _)| label == "Paths") {
                        rows.insert(at + 1, ("Path Length".into(), u.format(info["pathLength"].as_f64().unwrap_or(0.0))));
                    }
                    let area = info["pathArea"].as_f64().unwrap_or(0.0);
                    if area > 0.0
                        && let Some(at) = rows.iter().position(|(label, _)| label == "Path Length")
                    {
                        rows.insert(at + 1, ("Path Area".into(), u.format_area(area)));
                    }
                    rows
                }
                "graphicStyles" => names("graphicStyleNames"),
                "brushes" => brushes.to_vec(),
                "spotColors" => spot_objects.to_vec(),
                "patterns" => pattern_objects.to_vec(),
                "gradients" => gradient_objects.to_vec(),
                "symbols" => names("symbols"),
                "fonts" => fonts.to_vec(),
                "fontDetails" => font_details.to_vec(),
                "linkedImages" => images.iter().filter(|i| i.file.is_some()).map(|i| (i.name.clone(), i.value())).collect(),
                "repeats" => repeats.to_vec(),
                _ => images.iter().filter(|i| i.file.is_none()).map(|i| (i.name.clone(), i.value())).collect(),
            };
            Section { id, title, rows }
        })
        .collect()
}

/// `sections` as the plain-text report of document `name`: a heading, then each category's title
/// and rows.
pub fn report_text(name: &str, selection_only: bool, sections: &[Section]) -> String {
    let mut out = format!("Document Info: {name}\n");
    if selection_only {
        out.push_str("(the selection only)\n");
    }
    for sec in sections {
        out.push_str(&format!("\n{}\n", sec.title.to_uppercase()));
        if sec.rows.is_empty() {
            out.push_str("None\n");
        }
        for (label, value) in &sec.rows {
            if value.is_empty() {
                out.push_str(&format!("{label}\n"));
            } else {
                out.push_str(&format!("{label}: {value}\n"));
            }
        }
    }
    out
}

/// The text report of the active document (`document.info {format: "text"}` as a string).
pub fn report(s: &mut Session, selection_only: bool) -> Result<String> {
    let v = info(s, &json!({ "selectionOnly": selection_only, "format": "text" }))?;
    Ok(v["text"].as_str().unwrap_or_default().to_string())
}

/// The pattern paint `p` uses: the pattern's name.
fn pattern_label(p: &Paint) -> Option<String> {
    match p {
        Paint::Pattern { pattern, .. } => Some(pattern.clone()),
        _ => None,
    }
}

/// The gradient of paint `p`, unless it is clear all over: a freeform gradient with points of its
/// own whose points are all at an opacity of 0, or any other gradient with stops of which none
/// colors a part that draws ([`vectorcraft_color::Gradient::drawn_stops`]).
fn drawn_gradient(p: &Paint) -> Option<&vectorcraft_color::GradientPaint> {
    let Paint::Gradient(g) = p else { return None };
    let own_points = g.freeform.as_ref().filter(|f| g.gradient.kind == vectorcraft_color::GradientKind::Freeform && !f.points.is_empty());
    let draws = match own_points {
        Some(f) => f.points.iter().any(|p| p.opacity > 0.0),
        None => g.gradient.stops.is_empty() || g.gradient.drawn_stops().contains(&true),
    };
    draws.then_some(&**g)
}

/// The gradient paint `p` draws ([`drawn_gradient`]): the name of the gradient swatch it is linked
/// to, else its kind ("Linear gradient", "Radial gradient" or "Freeform gradient").
fn gradient_label(p: &Paint) -> Option<String> {
    let g = drawn_gradient(p)?;
    Some(g.swatch.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{} gradient", g.gradient.kind.label())))
}

/// Where [`gradient_label`]'s name for gradient paint `p` comes from: `swatch:<name>` for a
/// gradient linked to a swatch, else `kind:<kind>` (`linear`, `radial`, `conic`, `diamond` or
/// `freeform`). The two prefixes keep a swatch's name apart from a kind's name it reads like.
fn gradient_source(p: &Paint) -> Option<String> {
    let g = drawn_gradient(p)?;
    Some(match g.swatch.as_deref().filter(|s| !s.is_empty()) {
        Some(swatch) => format!("swatch:{swatch}"),
        None => format!("kind:{}", g.gradient.kind.label().to_ascii_lowercase()),
    })
}

/// For each of `names` (an object's [`gradient_label`]s), the kind it names when only a kind
/// gives that name: a name one of `sources` (the object's [`gradient_source`]s) gives as a kind's
/// and none gives as a swatch's, else null. A swatch named like a kind keeps its name even where
/// a gradient of that kind is listed under the same name.
fn gradient_kinds(names: &[String], sources: &[String]) -> Vec<Value> {
    names
        .iter()
        .map(|name| {
            if sources.iter().any(|s| s.strip_prefix("swatch:") == Some(name.as_str())) {
                return Value::Null;
            }
            sources
                .iter()
                .filter_map(|s| s.strip_prefix("kind:"))
                .find(|k| vectorcraft_color::GradientKind::parse(k).is_some_and(|kind| *name == format!("{} gradient", kind.label())))
                .map_or(Value::Null, |k| json!(k))
        })
        .collect()
}

/// The names of `d`'s spot color swatches: the swatches whose prints go to a plate of their own
/// ([`vectorcraft_doc::inks::inks`]). A name held by several swatches is the first one's, as
/// [`Document::swatch`] finds it, and the Registration swatch prints on every plate, so it is not
/// one.
fn spot_swatches(d: &Document) -> HashSet<&str> {
    let mut first: BTreeMap<&str, bool> = BTreeMap::new();
    for s in d.swatches_iter() {
        first.entry(s.name.as_str()).or_insert(s.spot && s.paint.color().is_some());
    }
    first.into_iter().filter(|&(name, spot)| spot && name != vectorcraft_color::swatch::REGISTRATION).map(|(name, _)| name).collect()
}

/// The spot colors paint `p` prints (`spots`: [`spot_swatches`]): the spot swatch a solid color is
/// linked to, or those a gradient's drawn stops ([`vectorcraft_color::Gradient::drawn_stops`]) are
/// linked to, each once, in the order of the stops. A link at a tint of 0 prints no ink, a stop that colors only parts of a
/// gradient at an opacity of 0 prints none, and a color that only looks like a spot color is not
/// linked to one.
fn spot_labels(spots: &HashSet<&str>, p: &Paint) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut add = |swatch: &Option<String>, tint: f32| {
        if let Some(name) = swatch
            && tint > 0.0
            && spots.contains(name.as_str())
            && !out.contains(name)
        {
            out.push(name.clone());
        }
    };
    match p {
        Paint::Solid { swatch, tint, .. } => add(swatch, *tint),
        Paint::Gradient(g) => {
            let drawn = g.gradient.drawn_stops();
            g.gradient.stops.iter().zip(drawn).filter(|&(_, d)| d).for_each(|(s, _)| add(&s.swatch, s.tint));
        }
        _ => {}
    }
    out
}

/// The type object `n` holds and the runs its layout draws, when it uses a spot color, a pattern or
/// a gradient (`spots`: [`spot_swatches`]): the runs with a glyph outline (list markers and ruby
/// included) or an underline or strikethrough bar. Spaces and line breaks draw no outline. A type
/// object's characters carry their own fill and stroke, and the type object's own fills and strokes
/// paint on its characters, so only those runs paint. The type is laid out with its inline
/// graphics' bounds resolved from `d`'s symbols, as the renderer lays it out.
fn painted_runs<'a>(d: &Document, spots: &HashSet<&str>, n: &'a Node) -> Option<(&'a vectorcraft_doc::TextObject, BTreeSet<usize>)> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let is_listed = |p: &Paint| matches!(p, Paint::Pattern { .. }) || drawn_gradient(p).is_some() || !spot_labels(spots, p).is_empty();
    let own = n.appearance.items.iter().any(|i| match i {
        vectorcraft_doc::AppearanceItem::Fill(f) => is_listed(&f.paint),
        vectorcraft_doc::AppearanceItem::Stroke(s) => is_listed(&s.paint),
    });
    if !own && !t.runs.iter().any(|r| is_listed(&r.style.fill) || is_listed(&r.style.stroke)) {
        return None;
    }
    Some((t, drawn_runs(d, t)))
}

/// The runs of type `t` that its layout draws: those with a glyph outline (list markers and ruby
/// included) or an underline or strikethrough bar, laid out as the renderer lays it out.
fn drawn_runs(d: &Document, t: &vectorcraft_doc::TextObject) -> BTreeSet<usize> {
    let db = vectorcraft_text::FontDb::global();
    let resolved = d.inline_resolved(t);
    let lay = vectorcraft_text::layout(db, &resolved);
    let mut painted: BTreeSet<usize> = lay.glyphs.iter().chain(&lay.ruby).filter(|g| !g.outline.elements().is_empty()).map(|g| g.run).collect();
    painted.extend(vectorcraft_text::decorations(&lay, db, &resolved).into_iter().map(|(run, _)| run));
    painted
}

/// The names a paint is listed by in a Document Info category: its spot colors, its pattern or its
/// gradient.
type PaintNames<'a> = dyn Fn(&Paint) -> Vec<String> + 'a;

/// The spot colors, patterns or gradients (`label`: [`spot_labels`], [`pattern_label`] or
/// [`gradient_label`], each paint's names) that `n`'s own fills and strokes paint, each once. A
/// hidden fill or stroke, a fill or stroke at an opacity of 0, a stroke with no width and a fill of
/// closed subpaths where there are none paint nothing, and neither does any fill or
/// stroke of a guide (drawn in the guide color), of a compound path's member (`members`: the
/// compound path's own fills and strokes paint it) or of type whose layout draws nothing
/// (`painted_runs`). An image's fills and strokes paint only where an effect gives them a shape.
fn own_paints(
    d: &Document,
    n: &Node,
    members: &HashSet<*const Node>,
    painted_runs: Option<&(&vectorcraft_doc::TextObject, BTreeSet<usize>)>,
    label: &PaintNames<'_>,
) -> Vec<String> {
    if matches!(n.kind, NodeKind::Path { guide: true, .. })
        || members.contains(&std::ptr::from_ref(n))
        || painted_runs.is_some_and(|(_, r)| r.is_empty())
        || n.appearance.items.iter().all(|i| label(i.paint()).is_empty())
    {
        return vec![];
    }
    // The names an image's shaped fills and strokes paint (their effects can transform the paint,
    // so they are matched by name).
    let shaped: Option<Vec<String>> = matches!(n.kind, NodeKind::Image(_))
        .then(|| vectorcraft_render::effects::image_paint(Some(d), n).into_iter().flat_map(|(_, _, item)| label(item.paint())).collect());
    let mut out: Vec<String> = vec![];
    for item in &n.appearance.items {
        if !item.visible() || item.opacity() <= 0.0 || matches!(item, vectorcraft_doc::AppearanceItem::Stroke(s) if s.width <= 0.0) {
            continue;
        }
        // Don't Fill Open Paths leaves nothing of a group's own fill when all its members are open.
        if vectorcraft_doc::open_fills::fills_nothing(n, item) {
            continue;
        }
        for name in label(item.paint()) {
            if shaped.as_ref().is_none_or(|s| s.contains(&name)) && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// [`pattern_label`] or [`gradient_label`] as the names [`own_paints`] takes.
fn one_label(label: fn(&Paint) -> Option<String>) -> impl Fn(&Paint) -> Vec<String> {
    move |p| label(p).into_iter().collect()
}

/// The brushes `n`'s own strokes draw with, in the order of its appearance. A hidden stroke, a
/// stroke at an opacity of 0, a stroke with no paint and a stroke with no width draw nothing, and neither does any stroke of a
/// guide (drawn in the guide color) or of a compound path's member (`members`: the compound path's
/// own strokes draw it). An image's strokes draw only where an effect gives them a shape, and only
/// paths, compound paths, type and images draw strokes of their own.
fn applied_brushes(d: &Document, n: &Node, members: &HashSet<*const Node>) -> Vec<String> {
    if matches!(n.kind, NodeKind::Path { guide: true, .. }) || members.contains(&std::ptr::from_ref(n)) {
        return vec![];
    }
    let brush = |item: &vectorcraft_doc::AppearanceItem| match item {
        vectorcraft_doc::AppearanceItem::Stroke(st) if item.visible() && st.opacity > 0.0 && !st.paint.is_none() && st.width > 0.0 => {
            st.brush.clone().filter(|b| !b.is_empty())
        }
        _ => None,
    };
    if matches!(n.kind, NodeKind::Image(_)) {
        return vectorcraft_render::effects::image_paint(Some(d), n).iter().filter_map(|(_, _, item)| brush(item)).collect();
    }
    let used: Vec<String> = n.appearance.items.iter().filter_map(brush).collect();
    if used.is_empty() {
        return used;
    }
    // A path or compound path with no segment gives its strokes nothing to follow, and neither does
    // type whose layout draws nothing (spaces and line breaks without an underline or strikethrough).
    let segments = |pd: &craft_geom::PathData| pd.subpaths.iter().any(|sp| sp.segment_count() > 0);
    let follows = match &n.kind {
        NodeKind::Path { .. } => n.path_data().is_some_and(segments),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(segments),
        NodeKind::Text(t) => !drawn_runs(d, t).is_empty(),
        // A brush on any other kind of object (a layer, a group, a ruler guide) is not listed.
        _ => false,
    };
    if follows { used } else { vec![] }
}

/// Whether `n` draws, as far as its own state goes: a hidden object, and an object at an opacity
/// of 0, paint no color, and neither do their members.
fn draws(n: &Node) -> bool {
    n.visible && n.opacity > 0.0
}

/// The object of `d` at index path `path`, with whether the groups and layers around it draw
/// ([`draws`]).
fn node_and_drawn<'a>(d: &'a Document, path: &[usize]) -> Option<(&'a Node, bool)> {
    let (first, rest) = path.split_first()?;
    let mut at: &Node = d.layers.get(*first)?;
    let mut drawn = true;
    for &i in rest {
        drawn &= draws(at);
        at = &**at.children()?.get(i)?;
    }
    Some((at, drawn))
}

/// The spot colors, the patterns and the gradients (`spots`: [`spot_swatches`]) that object `n`
/// paints, each once: those of its own fills and strokes ([`own_paints`], `members` included), of
/// its drawn characters and, for a grayscale or 1-bit image, of the color it is colorized with.
/// The fourth list gives where each gradient comes from: a swatch or a kind ([`gradient_source`]).
fn object_paints(d: &Document, spots: &HashSet<&str>, members: &HashSet<*const Node>, n: &Node) -> [Vec<String>; 4] {
    let (spot, pattern, gradient) = (|p: &Paint| spot_labels(spots, p), one_label(pattern_label), one_label(gradient_label));
    let gradient_from = one_label(gradient_source);
    let labels: [&PaintNames<'_>; 4] = [&spot, &pattern, &gradient, &gradient_from];
    let painted_runs = painted_runs(d, spots, n);
    let mut used = labels.map(|label| own_paints(d, n, members, painted_runs.as_ref(), label));
    // The characters' own paints: an inline graphic draws no outline and does not take its run's
    // paint (a list marker set in its run does), and a stroke with no width paints nothing.
    if let Some((t, painted)) = &painted_runs {
        for run in painted.iter().filter_map(|i| t.runs.get(*i)) {
            let stroke = (run.style.stroke_width > 0.0).then_some(&run.style.stroke);
            for paint in std::iter::once(&run.style.fill).chain(stroke) {
                for (used, label) in used.iter_mut().zip(labels) {
                    for name in label(paint) {
                        if !used.contains(&name) {
                            used.push(name);
                        }
                    }
                }
            }
        }
    }
    // A grayscale or 1-bit image colorized with a spot color prints it, while its pixels take the
    // color, as the renderer draws it.
    if let NodeKind::Image(im) = &n.kind
        && let Some(colorize) = n.extras().colorize.as_deref()
        && d.image_blob(im).is_some_and(|b| b.takes_colorize())
    {
        for name in spot(colorize) {
            if !used[0].contains(&name) {
                used[0].insert(0, name);
            }
        }
    }
    used
}

/// Filled area of a path's closed subpaths under its fill rule (holes subtracted; open subpaths left out).
fn closed_path_area(path: &craft_geom::PathData, rule: craft_geom::FillRule) -> f64 {
    let closed = craft_geom::PathData { subpaths: path.subpaths.iter().filter(|s| s.closed).cloned().collect() };
    if closed.subpaths.is_empty() {
        return 0.0;
    }
    let a = craft_pathops::area(&closed, rule);
    if a.is_finite() && a > 0.0 { a } else { 0.0 }
}

/// Recursively collects non-guide subpaths from a node and its descendants for compound path area calculation.
fn collect_compound_subpaths(n: &Node, subs: &mut Vec<craft_geom::SubPath>) {
    if n.is_guide() {
        return;
    }
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => {
            subs.extend(path.subpaths.clone());
        }
        NodeKind::Compound { children, .. } => {
            for c in children {
                collect_compound_subpaths(c, subs);
            }
        }
        _ => {
            if let Some((pd, _)) = super::pathops::node_path(n) {
                subs.extend(pd.subpaths);
            }
        }
    }
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "document.info";
    let category = str_param(p, "category");
    if let Some(c) = category.filter(|c| !CATEGORIES.iter().any(|(id, _)| id == c)) {
        let ids: Vec<&str> = CATEGORIES.iter().map(|(id, _)| *id).collect();
        return Err(bad(C, format!("category `{c}`: one of {}", ids.join(", "))));
    }
    let text = match str_param(p, "format") {
        None | Some("json") => false,
        Some("text") => true,
        Some(f) => return Err(bad(C, format!("format `{f}`: text or json"))),
    };
    let artboard_tool = artboard_tool_selection(s);
    let st = s.doc()?;
    let d = &st.doc;
    let selection_only = bool_or(p, "selectionOnly", false);
    // The document as it is drawn: Don't Fill Open Paths takes the fills of open paths, which then paint no color, pattern or
    // gradient. It holds the same objects in the same places.
    let shown = d.with_open_fills_hidden();
    let shown = &*shown;
    // Each root, as the document has it and as it is drawn, with whether the groups and layers around it draw: a selected
    // object inside a hidden group or layer, or one at an opacity of 0, paints nothing.
    let roots: Vec<(&Node, &Node, bool)> = if selection_only {
        let root = |id: &NodeId| {
            let path = d.index_path(*id)?;
            let (n, drawn) = node_and_drawn(d, &path)?;
            Some((n, node_and_drawn(shown, &path)?.0, drawn))
        };
        st.selection.objects.iter().filter_map(root).collect()
    } else {
        d.layers.iter().zip(&shown.layers).map(|(l, painted)| (&**l, &**painted, true)).collect()
    };
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    // The paths' total length, as Document Info › Objects shows it (the length of a cut line, a
    // strip of LEDs along the letters, #1958).
    let path_length = super::object::paths_length(roots.iter().map(|(root, ..)| *root));
    let mut path_area = 0.0;
    // The area normalizes every closed path's geometry, so it is worked out only for a request
    // that covers the Objects category and does not turn it off with `pathArea: false`.
    let want_area = bool_or(p, "pathArea", true) && category.is_none_or(|c| c == "objects");
    // Each font with the number of text objects set in it.
    let mut fonts: BTreeMap<super::fonts::UsedFont, usize> = BTreeMap::new();
    let mut images: BTreeMap<String, Value> = BTreeMap::new();
    let mut image_rows: Vec<ImageRow> = vec![];
    // Whether the request being served may read each linked file (a relative path read from the
    // document's folder), checked once per file.
    let mut readable: HashMap<String, bool> = HashMap::new();
    let link_doc = super::links::LinkBase::of(st).doc;
    let mut may_read = |stored: &str| {
        *readable.entry(stored.to_string()).or_insert_with(|| {
            let resolved = super::fileio::document_path(stored, link_doc).ok();
            crate::file_access::check_read(resolved.as_deref().unwrap_or(stored)).is_ok()
        })
    };
    let mut patterns = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    // `spot_objects`, `spot_rows` and `spot` hold the `spotObjects` entries, the rows of the objects filled or stroked with a spot
    // color, in walk order, and the spot colors they use. `spot_swatches` names the document's spot colors once, for every paint.
    let spot_swatches = spot_swatches(d);
    let mut spot_objects: Vec<Value> = vec![];
    let mut spot_rows: Vec<(String, String)> = vec![];
    let mut spot = BTreeSet::new();
    let mut styles: Vec<&str> = if selection_only { vec![] } else { d.graphic_styles.iter().map(|g| g.name.as_str()).collect() };
    // `library` holds the Brushes panel's brushes, and `brushes` the brushes the visited objects' strokes draw with, each once,
    // in walk order.
    let library = vectorcraft_brush::library(d);
    let mut brushes: Vec<String> = vec![];
    // `repeats` and `repeat_rows` hold the `repeatObjects` entries and the rows of the Repeat objects that the walk visits, in walk order.
    let mut repeats: Vec<Value> = vec![];
    let mut repeat_rows: Vec<(String, String)> = vec![];
    // `pattern_objects` and `pattern_rows` hold the `patternObjects` entries and the rows of the objects filled or stroked with a pattern, in walk order.
    let mut pattern_objects: Vec<Value> = vec![];
    let mut pattern_rows: Vec<(String, String)> = vec![];
    // `gradient_objects`, `gradient_rows` and `gradients` hold the `gradientObjects` entries, the rows of the objects filled or stroked
    // with a gradient, in walk order, and the gradients they use.
    let mut gradient_objects: Vec<Value> = vec![];
    let mut gradient_rows: Vec<(String, String)> = vec![];
    let mut gradients = BTreeSet::new();
    // The objects the walk has visited: a selection can hold a group and objects inside it, and each object counts once.
    // The set holds each object's address, so two objects that share an id (as a damaged file can hold) count as two.
    let mut seen: HashSet<*const Node> = HashSet::new();
    // The members of the drawn document's compound paths: the compound path's own fills and strokes paint them.
    let mut members: HashSet<*const Node> = HashSet::new();
    shown.walk(|n| {
        if let NodeKind::Compound { children, .. } = &n.kind {
            members.extend(children.iter().map(|c| std::ptr::from_ref(&**c)));
        }
    });
    let mut held_gradients = HeldGradients::new(shown, &spot_swatches, &members);
    // The members of the compound paths that the roots contain. Only these leave their area to the compound.
    let mut compound_members: HashSet<*const Node> = HashSet::new();
    for (r, ..) in roots.iter().filter(|_| want_area) {
        r.walk(&mut |n| {
            if let NodeKind::Compound { children, .. } = &n.kind {
                for c in children {
                    c.walk(&mut |descendant| {
                        compound_members.insert(std::ptr::from_ref(descendant));
                    });
                }
            }
        });
    }
    // Depth first, in paint order, as `Node::walk` visits: each object with whether it and the groups and layers around it
    // draw. An object that does not draw is still counted, and its members are visited.
    let mut stack: Vec<(&Node, &Node, bool)> = vec![];
    for root in roots {
        stack.push(root);
        while let Some((n, painted, around)) = stack.pop() {
            if !seen.insert(std::ptr::from_ref(n)) {
                continue;
            }
            let drawn = around && draws(n);
            if let (Some(ch), Some(painted)) = (n.children(), painted.children()) {
                stack.extend(ch.iter().zip(painted).rev().map(|(c, painted)| (&**c, &**painted, drawn)));
            }
            let k = match &n.kind {
                // The Guides row counts paths made into guides; ruler guides are not objects.
                NodeKind::Layer { .. } | NodeKind::RulerGuide { .. } => None,
                NodeKind::Group { clip: true, .. } => Some("clipGroups"),
                NodeKind::Group { .. } => Some("groups"),
                NodeKind::Path { guide: true, .. } => Some("guides"),
                NodeKind::Path { path, rule, .. } => {
                    if want_area && !compound_members.contains(&std::ptr::from_ref(n)) {
                        path_area += closed_path_area(path, *rule);
                    }
                    Some("paths")
                }
                NodeKind::Compound { children, rule } => {
                    if want_area && !compound_members.contains(&std::ptr::from_ref(n)) {
                        let mut subs = Vec::new();
                        for c in children {
                            collect_compound_subpaths(c, &mut subs);
                        }
                        path_area += closed_path_area(&craft_geom::PathData::new(subs), *rule);
                    }
                    Some("compoundPaths")
                }
                NodeKind::Text(t) => {
                    count_fonts(&mut fonts, t);
                    Some("textObjects")
                }
                NodeKind::Image(im) => {
                    // A linked file outside a confined request's read roots: `link` is null, and the row
                    // names the file alone.
                    let link = im.link.as_ref().map(|l| (l, may_read(&l.path)));
                    images.insert(
                        im.key.clone(),
                        json!({ "width": im.width, "height": im.height, "linked": im.link.is_some(), "link": link.and_then(|(l, ok)| ok.then_some(&l.path)) }),
                    );
                    let file = link.map(|(l, ok)| if ok { l.path.clone() } else { l.name().to_string() });
                    image_rows.push(ImageRow::of(d, n, im, file));
                    Some("images")
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    symbols.insert(d.base_symbol(symbol).to_string());
                    Some("symbolInstances")
                }
                NodeKind::Blend { .. } => Some("blends"),
                NodeKind::Envelope { .. } => Some("envelopes"),
                NodeKind::Mesh(_) => Some("meshes"),
                NodeKind::Repeat(_) => Some("repeats"),
                NodeKind::PlacedDocument(_) => Some("placedDocuments"),
                NodeKind::Intertwine { .. } => Some("intertwines"),
            };
            if let Some(k) = k {
                *counts.entry(k).or_default() += 1;
            }
            // The spot colors, the patterns and the gradients this object paints, each once, and where each gradient comes from;
            // none when it does not draw.
            let [used_spots, used_patterns, mut used_gradients, mut used_sources] =
                if drawn { object_paints(d, &spot_swatches, &members, painted) } else { Default::default() };
            // Gradient Objects also gives the gradients the object contains in its opacity mask and in the symbols it shows.
            if drawn {
                held_gradients.add_to(painted, &mut used_gradients, &mut used_sources);
            }
            // Objects counts the objects that Spot Color Objects, Pattern Objects and Gradient Objects list.
            if !used_spots.is_empty() {
                let name = n.display_name();
                spot.extend(used_spots.iter().cloned());
                spot_rows.push((name.clone(), used_spots.join(", ")));
                spot_objects.push(json!({ "id": n.id.0, "name": name, "spotColors": used_spots }));
                *counts.entry("spots").or_default() += 1;
            }
            if !used_patterns.is_empty() {
                let name = n.display_name();
                patterns.extend(used_patterns.iter().cloned());
                pattern_rows.push((name.clone(), used_patterns.join(", ")));
                pattern_objects.push(json!({ "id": n.id.0, "name": name, "patterns": used_patterns }));
                *counts.entry("patterns").or_default() += 1;
            }
            if !used_gradients.is_empty() {
                let name = n.display_name();
                gradients.extend(used_gradients.iter().cloned());
                gradient_rows.push((name.clone(), used_gradients.join(", ")));
                let kinds = gradient_kinds(&used_gradients, &used_sources);
                gradient_objects.push(json!({ "id": n.id.0, "name": name, "gradients": used_gradients, "kinds": kinds }));
                *counts.entry("gradients").or_default() += 1;
            }
            if n.extras().mask.is_some() {
                *counts.entry("opacityMasks").or_default() += 1;
            }
            if !n.appearance.effects.is_empty() {
                *counts.entry("liveEffects").or_default() += 1;
            }
            if selection_only
                && let Some(g) = super::style::linked_style(d, n)
                && !styles.contains(&g.name.as_str())
            {
                styles.push(&g.name);
            }
            if drawn {
                for b in applied_brushes(d, painted, &members) {
                    if !brushes.contains(&b) {
                        brushes.push(b);
                    }
                }
            }
            if let NodeKind::Repeat(spec) = &n.kind {
                let (entry, row) = repeat_entry(d, n, spec);
                repeats.push(entry);
                repeat_rows.push(row);
            }
        }
    }
    // The document's fonts include those of the type in opacity masks and in the art of its
    // symbols, patterns and graph designs, as Find Font lists them. Each of those text objects counts
    // once, however many objects show it.
    if !selection_only {
        for (_, t, _) in super::fonts::art_texts_of(d) {
            count_fonts(&mut fonts, t);
        }
    }
    let font_names: Vec<String> = fonts.keys().map(super::fonts::font_label).collect();
    let (font_uses, font_use_rows): (Vec<Value>, Vec<(String, String)>) = fonts.iter().map(|(f, n)| font_use(f, *n)).unzip();
    let (font_entries, font_rows): (Vec<Value>, Vec<(String, String)>) = fonts.keys().map(font_detail).unzip();
    // The image objects in walk order, as Linked Images and Embedded Images list them.
    let image_objects: Vec<Value> = image_rows.iter().map(ImageRow::entry).collect();
    // Each brush the art uses with its type, found by name in the Brushes panel as the renderer finds it (the first of two
    // brushes with one name); a brush the panel does not hold draws as a plain stroke and has no type. A row names the type
    // as the New Brush dialog does (`Art Brush`), and the panel translates these values when it shows them.
    let mut kinds: HashMap<&str, &vectorcraft_brush::BrushKind> = HashMap::new();
    for b in &library {
        kinds.entry(b.name.as_str()).or_insert(&b.kind);
    }
    let brush_entries: Vec<Value> =
        brushes.iter().map(|name| json!({ "name": name, "type": kinds.get(name.as_str()).map(|k| k.type_id()) })).collect();
    let brush_rows: Vec<(String, String)> = brushes
        .iter()
        .map(|name| {
            (name.clone(), kinds.get(name.as_str()).map_or_else(|| "missing from the Brushes panel".to_string(), |k| format!("{} Brush", k.label())))
        })
        .collect();
    let mut out = json!({
        "document": document_summary(d),
        "objects": counts,
        "pathLength": path_length,
        "pathArea": want_area.then_some(path_area),
        "fonts": font_names,
        "fontUses": font_uses,
        "fontDetails": font_entries,
        "images": images,
        "imageObjects": image_objects,
        "symbols": symbols,
        "spotColors": spot,
        "spotColorNames": spot,
        "spotObjects": spot_objects,
        "swatches": d.swatches_iter().count(),
        "graphicStyles": d.graphic_styles.len(),
        "graphicStyleNames": styles,
        "brushNames": brushes,
        "brushes": brush_entries,
        "panelBrushNames": library.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(),
        "repeatObjects": repeats,
        "characterStyles": d.char_styles.len(),
        "paragraphStyles": d.para_styles.len(),
        "patterns": d.patterns.len(),
        "patternNames": patterns,
        "patternObjects": pattern_objects,
        "gradientNames": gradients,
        "gradientObjects": gradient_objects,
    });
    // The document's name: its file's, else its title.
    out["document"]["name"] = json!(st.title());
    let (selected_entries, selected_rows) = artboard_tool.map(|(picked, active)| selected_artboard_rows(d, &picked, active)).unwrap_or_default();
    out["document"]["selectedArtboards"] = json!(selected_entries);
    let sections = sections(
        d,
        &out,
        &selected_rows,
        &font_use_rows,
        &font_rows,
        &image_rows,
        &brush_rows,
        &repeat_rows,
        &spot_rows,
        &pattern_rows,
        &gradient_rows,
        category,
    );
    if text {
        return Ok(json!({ "text": report_text(&st.title(), selection_only, &sections) }));
    }
    out["sections"] = sections.iter().map(|s| json!({ "id": s.id, "title": s.title, "rows": s.rows })).collect();
    Ok(out)
}

fn document_summary(d: &Document) -> Value {
    let u = d.units.points();
    json!({
        "title": d.title,
        "colorMode": match d.color_mode { ColorMode::Rgb => "RGB", ColorMode::Cmyk => "CMYK" },
        "units": d.units.label(),
        "unitId": d.units.key(),
        "artboards": d.artboards.iter().map(|a| json!({ "name": a.name, "width": a.rect.width() / u, "height": a.rect.height() / u })).collect::<Vec<_>>(),
        "rasterEffectsPpi": d.raster_effects_ppi,
        "transparency": {
            "gridSize": d.setup.grid_size.id(),
            "gridColors": d.setup.grid_colors.map(|c| c.to_hex()),
            "gridColorsName": d.setup.grid_colors_name(),
            "simulatePaper": d.setup.simulate_paper,
            "flattenerPreset": d.setup.flattener(),
        },
    })
}

/// The affine snapping `b` to whole pixels (`half`: edges on half pixels, for odd stroke weights).
fn snap_xf(b: Rect, half: bool) -> Affine {
    let off = if half { 0.5 } else { 0.0 };
    let snap = |v: f64| (v - off).round() + off;
    let (x0, y0) = (snap(b.x0), snap(b.y0));
    // Keep at least one pixel of size; widths snap to whole pixels.
    let (w, h) = (b.width().round().max(if b.width() > 0.0 { 1.0 } else { 0.0 }), b.height().round().max(if b.height() > 0.0 { 1.0 } else { 0.0 }));
    let sx = if b.width() > 1e-9 { w / b.width() } else { 1.0 };
    let sy = if b.height() > 1e-9 { h / b.height() } else { 1.0 };
    Affine::translate((x0, y0)) * Affine::scale_non_uniform(sx, sy) * Affine::translate((-b.x0, -b.y0))
}

fn pixel_perfect(s: &mut Session, p: &Value) -> Result<Value> {
    let mut ids: Vec<NodeId> = if p.get("ids").is_some() || p.get("id").is_some() {
        super::edit::outermost(&s.doc()?.doc, targets(s, p)?)
    } else {
        super::edit::selected_roots(s)?
    };
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));
    let n = ids.len();
    s.edit_with_mesh_transforms("Make Pixel Perfect", |d, _, record| {
        for id in &ids {
            let Some(node) = d.node_mut(*id) else { continue };
            // Whole-pixel stroke weights; odd ones centre on half pixels.
            let mut odd = false;
            for item in &mut node.appearance.items {
                if let vectorcraft_doc::AppearanceItem::Stroke(st) = item
                    && st.width > 0.0
                {
                    st.width = st.width.round().max(1.0);
                    odd |= st.width as i64 % 2 == 1 && st.align == vectorcraft_doc::StrokeAlign::Center;
                }
            }
            if let Some(b) = node.geometric_bounds() {
                let xf = snap_xf(b, odd);
                node.transform(xf, false);
                record(*id, xf, Default::default());
            }
        }
        Ok(())
    })?;
    Ok(json!({ "count": n }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedding_permissions_read_from_fs_type() {
        assert_eq!(embedding_label(0), "embedding allowed");
        assert_eq!(embedding_label(0x0002), "embedding not allowed");
        assert_eq!(embedding_label(0x0004 | 0x0100), "embedding for preview and print");
        assert_eq!(embedding_label(0x0008), "embedding for editing");
        // As exports read it: bitmap embedding only, the restricted bit with reserved bit 0, the
        // most permissive of several usage bits.
        assert_eq!(embedding_label(0x0200), "embedding not allowed");
        assert_eq!(embedding_label(0x0003), "embedding not allowed");
        assert_eq!(embedding_label(0x0006), "embedding for preview and print");
        assert_eq!(embedding_label(0x000c), "embedding for editing");
        // `fontDetails` names each permission by id.
        assert_eq!(
            [0, 0x0002, 0x0104, 0x0008, 0x0200, 0x000c].map(embedding_id),
            ["allowed", "forbidden", "previewPrint", "editing", "forbidden", "editing"]
        );
    }

    /// `fontDetails` gives each Font Details row's facts as values, in the rows' order: how the
    /// font was found, the face shown, its file (null for a built-in face) and its embedding
    /// permission. The rows and the report stay in English.
    #[test]
    fn info_exposes_structured_font_details_without_changing_english_rows() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Hi"})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Heavy", "font": "Source Sans 3", "style": "Black Wide"})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 80, "text": "Gone", "font": "Qx Absent Family"})).unwrap();
        let i = s.execute("document.info", &json!({"category": "fontDetails"})).unwrap();
        let (entries, rows) = (i["fontDetails"].as_array().unwrap(), i["sections"][0]["rows"].as_array().unwrap());
        assert_eq!(entries.iter().map(|e| e["font"].clone()).collect::<Vec<_>>(), rows.iter().map(|r| r[0].clone()).collect::<Vec<_>>());
        let at = |prefix: &str| entries.iter().position(|e| e["font"].as_str().unwrap().starts_with(prefix)).unwrap();
        let regular = at("Source Sans 3 Regular");
        assert_eq!(
            entries[regular],
            json!({"font": "Source Sans 3 Regular", "match": "exact", "family": "Source Sans 3", "style": "Regular", "file": null, "embedding": "allowed"})
        );
        assert_eq!(rows[regular][1], "built in; embedding allowed");
        let (wide, e) = (at("Source Sans 3 Black Wide"), &entries[at("Source Sans 3 Black Wide")]);
        assert_eq!((e["match"].as_str(), e["family"].as_str()), (Some("style"), Some("Source Sans 3")), "{e}");
        let file = e["file"].as_str().unwrap_or("built in");
        let fs_type = [("allowed", 0), ("forbidden", 0x0002), ("previewPrint", 0x0004), ("editing", 0x0008)]
            .into_iter()
            .find_map(|(id, bits)| (e["embedding"] == id).then_some(bits))
            .unwrap();
        let found = format!("{file}; {}", embedding_label(fs_type));
        assert_eq!(rows[wide][1], format!("substituted: shown in Source Sans 3 {} ({found})", e["style"].as_str().unwrap()));
        let (gone, e) = (at("Qx Absent Family"), &entries[at("Qx Absent Family")]);
        assert!(e["file"].is_null() && e["embedding"].is_null(), "{e}");
        match e["match"].as_str() {
            Some("missingWithFallback") => {
                assert_eq!(rows[gone][1], format!("missing: shown in {} {}", e["family"].as_str().unwrap(), e["style"].as_str().unwrap()))
            }
            Some("missing") => assert_eq!((rows[gone][1].as_str(), e["family"].is_null()), (Some("missing"), true)),
            m => panic!("{m:?}"),
        }
        let text = s.execute("document.info", &json!({"category": "fontDetails", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("Source Sans 3 Regular: built in; embedding allowed\n"), "{text}");
    }
}
