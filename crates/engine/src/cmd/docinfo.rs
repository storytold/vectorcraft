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
            "{selectionOnly?, category?: document|objects|graphicStyles|brushes|spotColors|patterns|gradients|symbols|fonts|fontDetails|linkedImages|embeddedImages|repeats (only that one in sections and the text), pathArea?: bool (default true; false skips the paths' area pass, as a category other than objects does), format?: \"text\" (→ {text}: the report Document Info › Save… and Package write)} → {document: {…, units (English), unitId: the units' Preferences › Units id (points, millimeters, feetInches, …), rasterEffectsPpi, transparency: {gridSize: small|medium|large, gridColors: [#rrggbb, #rrggbb], gridColorsName (a preset's name or Custom), simulatePaper, flattenerPreset} (File › Document Setup's transparency settings, which the document category lists), selectedArtboards: [{index, name, width, height, x, y}] (while the Artboard tool is the current tool, the artboards it has selected, in the document's units, x and y those of the top-left corner from the ruler origin of its active artboard, which the document category lists after the artboards; else empty)}, objects: {paths, compoundPaths, groups, …}, pathLength: pt (the paths' total length, compound paths' included, guides left out), pathArea: pt² (the paths' total area, compound paths' included, guides left out; null unless the request covers the Objects category (no category, or objects) and pathArea? is not false: the area pass normalizes every closed path's geometry, so a caller showing another category can skip it), fonts (the type in opacity masks and in the art of symbols, patterns and graph designs included; with selectionOnly: the selected type's), fontUses: [{font, type: truetype|opentype|unknown, uses}] (each font of fonts, in order: truetype or opentype by the outlines (glyf, or CFF or CFF2) of the face its type is drawn in, unknown for a font not installed in the family and style it names; uses: the text objects set in it, each once however many of its runs use the font, the type in a mask or in a symbol's, pattern's or graph design's art once however many objects show it; the fonts category's rows give them as `TrueType; 2 uses`), fontDetails: [{font, match: exact|style|missingWithFallback|missing, family, style, file, embedding: allowed|editing|previewPrint|forbidden|null}] (each font of fonts, in order: how it was found, the face shown (null when none), that face's file name (null for a built-in face) and what its license allows), images, imageObjects: [{name, width, height, linked, file, format, effectivePpi, memoryBytes, storedBytes}] (the image objects in the order Linked Images and Embedded Images list them; file: what a linked image's row shows, null for an embedded one; format: a linked image's file format by its extension, else the format of the pixels the document holds, null when unknown; effectivePpi: [x, y] pixels per inch at the size it is placed at, a distorted image measured at its middle, null when it has no area; memoryBytes: for an embedded image width × height × 4, the bytes of the 8-bit RGBA pixels it is drawn from, else null; storedBytes: for an embedded image the bytes of the encoded image the document holds, else null; a Linked Images row gives the format, the size, the resolution and the file (`PNG; 1200 × 800 px; 150 ppi — /art/photo.png`), an Embedded Images row the format, the size and the memory (`PNG; 1200 × 800 px; estimated memory 3.7 MiB`)), swatches, graphicStyleNames (with selectionOnly: the styles the selected objects are linked to), brushNames (the brushes the art's drawn strokes use, each once; with selectionOnly: those the selected objects' strokes use), brushes: [{name, type: calligraphic|scatter|art|pattern|bristle|null}] (those brushes with their types; null: not in the Brushes panel), panelBrushNames (the Brushes panel's brushes), repeatObjects: [{id, name, type: radial|grid|mirror, instances, rows?, cols?}] (the Repeat objects, those in groups and other repeats included; with selectionOnly: those in the selection), spotObjects: [{id, name, spotColors}] (the objects filled or stroked with a spot color swatch, as a solid color or in the stops of a gradient that color a part of it above opacity 0 (a stop at opacity 0 counts only where it mixes with a stop above opacity 0 over a stretch of some width), at a tint above 0, and grayscale images colorized with one, each once, by the rules patternObjects follows, with the spot colors they use; Registration and process colors are not spot colors; objects.spots counts them), spotColorNames and spotColors (the spot colors those objects use), patternObjects: [{id, name, patterns}] (the objects filled or stroked with a pattern, each once, those in groups and type whose drawn characters use one included, hidden fills and strokes, fills and strokes at an opacity of 0, strokes with no width, guides, compound path members' own fills and strokes, images' fills and strokes without a shape and characters that draw nothing left out, with the patterns they use, which objects.patterns counts; with selectionOnly: those in the selection), patternNames (the patterns those objects use), gradientObjects: [{id, name, gradients, kinds}] (the objects filled or stroked with a gradient, by the same rules, a gradient that draws nothing left out (a freeform gradient with points of its own, all at an opacity of 0, or any other gradient with stops of which none colors a part of it above opacity 0; one with neither points nor stops is listed), and the objects that contain such a gradient in their opacity mask, unless the mask is disabled, or in the art of a symbol they show, as an instance or inline in type, nested symbols included and each instance with its own changes to the art, except masks and symbols that do not draw (inside a compound path or compound shape, on a clipping path without paint or on a Repeater's boundary) and the fills and strokes of symbol art a Repeater paints in a sampled color, whose opacity masks and inline graphics still count; gradient meshes and the gradients that effects draw are not listed; with the gradients they use: a linked gradient swatch's name, else its kind's name, such as Linear gradient; kinds gives each one's kind, linear|radial|conic|diamond|freeform, when it is named by its kind, else null; objects.gradients counts them), gradientNames (the gradients those objects use), …, sections: [{id, title, rows: [[label, value]]}] (the panel's categories; fontDetails: each font's file and whether its license lets it be embedded)}. An image linked to a file outside the automation read roots has link null, and its Linked Images row names the file alone. brushNames, brushes, spotObjects, patternObjects and gradientObjects leave out hidden objects, objects at an opacity of 0 and the objects inside a hidden group or layer or one at an opacity of 0 (with selectionOnly too), their characters' paints and colorized images included; objects still counts them as paths, groups and the other kinds",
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
    if im.link.is_some() && d.images.get(&im.key).is_some_and(vectorcraft_doc::ImageBlob::is_separated) {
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
/// hidden fill or stroke, a fill or stroke at an opacity of 0 and a stroke with no width paint
/// nothing, and neither does any fill or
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
    // Each root with whether the groups and layers around it draw: a selected object inside a hidden group or layer, or one
    // at an opacity of 0, paints nothing.
    let roots: Vec<(&Node, bool)> = if selection_only {
        st.selection.objects.iter().filter_map(|id| node_and_drawn(d, &d.index_path(*id)?)).collect()
    } else {
        d.layers.iter().map(|l| (&**l, true)).collect()
    };
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    // The paths' total length, as Document Info › Objects shows it (the length of a cut line, a
    // strip of LEDs along the letters, #1958).
    let path_length = super::object::paths_length(roots.iter().map(|(root, _)| *root));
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
    // The members of the document's compound paths: the compound path's own fills and strokes paint them.
    let mut members: HashSet<*const Node> = HashSet::new();
    d.walk(|n| {
        if let NodeKind::Compound { children, .. } = &n.kind {
            members.extend(children.iter().map(|c| std::ptr::from_ref(&**c)));
        }
    });
    let mut held_gradients = HeldGradients::new(d, &spot_swatches, &members);
    // The members of the compound paths that the roots contain. Only these leave their area to the compound.
    let mut compound_members: HashSet<*const Node> = HashSet::new();
    for (r, _) in roots.iter().filter(|_| want_area) {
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
    let mut stack: Vec<(&Node, bool)> = vec![];
    for (r, drawn) in roots {
        stack.push((r, drawn));
        while let Some((n, around)) = stack.pop() {
            if !seen.insert(std::ptr::from_ref(n)) {
                continue;
            }
            let drawn = around && draws(n);
            if let Some(ch) = n.children() {
                stack.extend(ch.iter().rev().map(|c| (&**c, drawn)));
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
                if drawn { object_paints(d, &spot_swatches, &members, n) } else { Default::default() };
            // Gradient Objects also gives the gradients the object contains in its opacity mask and in the symbols it shows.
            if drawn {
                held_gradients.add_to(n, &mut used_gradients, &mut used_sources);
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
                for b in applied_brushes(d, n, &members) {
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
    fn info_counts_objects_fonts_and_selection_only() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("paint.setFill", &json!({"gradient": gradient})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap()["id"].clone();
        // New type starts black (#7975); filled with the gradient, its characters make it a gradient object too.
        s.execute("paint.setFill", &json!({"gradient": gradient, "ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            (i["objects"]["paths"].as_u64(), i["objects"]["textObjects"].as_u64(), i["objects"]["gradients"].as_u64()),
            (Some(1), Some(1), Some(2))
        );
        assert_eq!((i["gradientObjects"][0]["id"].clone(), i["gradientObjects"][1]["id"].clone()), (r.clone(), t));
        assert_eq!(i["fonts"][0], "Source Sans 3 Regular");
        assert_eq!(i["document"]["artboards"][0]["width"], 200.0);
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["textObjects"].is_null() && i["objects"]["paths"] == 1);
    }

    /// The Document category's rows from `info`, as (label, value) pairs.
    fn document_rows(i: &Value) -> Vec<(String, String)> {
        let doc = i["sections"].as_array().unwrap().iter().find(|s| s["id"] == "document").unwrap();
        doc["rows"].as_array().unwrap().iter().map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_str().unwrap().to_string())).collect()
    }

    /// Document lists File › Document Setup's transparency settings: the grid's size and colors
    /// (a preset's name, else both colors), Simulate Colored Paper and the flattener preset.
    #[test]
    fn info_lists_the_transparency_settings() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        let t = &i["document"]["transparency"];
        assert_eq!(
            (t["gridSize"].clone(), t["gridColorsName"].clone(), t["simulatePaper"].clone(), t["flattenerPreset"].clone()),
            (json!("medium"), json!("Light"), json!(false), json!("Medium Resolution"))
        );
        let rows = document_rows(&i);
        let at = rows.iter().position(|(l, _)| l == "Raster Effects").unwrap();
        let expected =
            [("Grid Size", "Medium"), ("Grid Colors", "Light"), ("Simulate Colored Paper", "Off"), ("Flattener Preset", "Medium Resolution")];
        assert_eq!(rows[at + 1..at + 5], expected.map(|(l, v)| (l.to_string(), v.to_string())), "{rows:?}");
        s.execute(
            "document.setup",
            &json!({"gridSize": "large", "gridColors": ["#ff0000", "#00ff00"], "simulatePaper": true, "flattenerPreset": "High Resolution"}),
        )
        .unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(i["document"]["transparency"]["gridColors"], json!(["#ff0000", "#00ff00"]));
        assert_eq!(i["document"]["transparency"]["gridColorsName"], "Custom");
        let rows = document_rows(&i);
        let expected =
            [("Grid Size", "Large"), ("Grid Colors", "#ff0000, #00ff00"), ("Simulate Colored Paper", "On"), ("Flattener Preset", "High Resolution")];
        assert_eq!(rows[at + 1..at + 5], expected.map(|(l, v)| (l.to_string(), v.to_string())), "{rows:?}");
        let report = s.execute("document.info", &json!({"category": "document", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(report.contains("Grid Colors: #ff0000, #00ff00\nSimulate Colored Paper: On\nFlattener Preset: High Resolution\n"), "{report}");
    }

    /// While the Artboard tool is the current tool, Document lists each artboard it has selected
    /// after the artboards: its name, width, height and the X and Y of its top-left corner from the
    /// ruler origin of the tool's active artboard. With another tool it lists none.
    #[test]
    fn info_lists_the_artboards_the_artboard_tool_selected() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("artboard.new", &json!({"x": 150, "y": 40, "width": 60, "height": 80})).unwrap();
        s.execute("artboard.new", &json!({"x": 400, "y": 10, "width": 100, "height": 50})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 2, "name": "Back"})).unwrap();
        let before = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(before["document"]["selectedArtboards"], json!([]));
        s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
        s.set_tool_option("selected", &json!([2, 1, 7]));
        let i = s.execute("document.info", &json!({})).unwrap();
        // Artboard 2 is active: positions are measured from its top-left corner.
        assert_eq!(
            i["document"]["selectedArtboards"],
            json!([
                {"index": 1, "name": "Artboard 2", "width": 60.0, "height": 80.0, "x": -250.0, "y": 30.0},
                {"index": 2, "name": "Back", "width": 100.0, "height": 50.0, "x": 0.0, "y": 0.0},
            ])
        );
        let rows = document_rows(&i);
        let at = rows.iter().position(|(l, _)| l == "Artboards").unwrap() + 4;
        let expected = [
            ("Artboard", "Artboard 2"),
            ("Width", "60 pt"),
            ("Height", "80 pt"),
            ("X", "-250 pt"),
            ("Y", "30 pt"),
            ("Artboard", "Back"),
            ("Width", "100 pt"),
            ("Height", "50 pt"),
            ("X", "0 pt"),
            ("Y", "0 pt"),
            ("Raster Effects", "72 ppi"),
        ];
        assert_eq!(rows[at..at + 11], expected.map(|(l, v)| (l.to_string(), v.to_string())), "{rows:?}");
        // The rows follow the document's units and its ruler origin.
        s.execute("document.setup", &json!({"units": "Millimeters"})).unwrap();
        s.execute("document.setRulerOrigin", &json!({"x": 390, "y": 0, "artboard": 2})).unwrap();
        s.set_tool_option("selected", &json!([2]));
        let i = s.execute("document.info", &json!({"category": "document"})).unwrap();
        let entry = &i["document"]["selectedArtboards"];
        assert_eq!((entry.as_array().unwrap().len(), entry[0]["index"].clone()), (1, json!(2)));
        assert!((entry[0]["x"].as_f64().unwrap() - 10.0 * 25.4 / 72.0).abs() < 1e-9, "{entry}");
        let rows = document_rows(&i);
        assert!(rows.contains(&("X".into(), "3.5278 mm".into())) && rows.contains(&("Y".into(), "3.5278 mm".into())), "{rows:?}");
        // Another tool: no artboard rows.
        s.select_tool("selection", crate::tooling::ViewInfo::default()).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(i["document"]["selectedArtboards"], json!([]));
        assert!(!document_rows(&i).iter().any(|(l, _)| l == "X"), "{:?}", document_rows(&i));
    }

    /// Document Info's fonts include the type in an opacity mask, in a symbol's art and in a
    /// pattern swatch that nothing paints with; with `selectionOnly`, only the selected type's.
    #[test]
    fn info_fonts_include_masks_symbols_and_patterns() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        let text = |s: &mut Session, font: &str| id(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi", "font": font})).unwrap());
        let rect = |s: &mut Session| id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
        let (masked, in_symbol) = (rect(&mut s), rect(&mut s));
        for (owner, font) in [(masked, "Mask Family"), (in_symbol, "Symbol Mask Family")] {
            let t = text(&mut s, font);
            s.edit("Mask", |d, _| {
                let art = d.remove(t)?;
                d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
                Ok(())
            })
            .unwrap();
        }
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
        let t = text(&mut s, "Pattern Family");
        s.execute("object.pattern.make", &json!({"ids": [t.0], "name": "Unused", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let plain = text(&mut s, "Source Sans 3");
        let fonts = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["fonts"].clone();
        assert_eq!(
            fonts(&mut s, json!({})),
            json!(["Mask Family Regular", "Pattern Family Regular", "Source Sans 3 Regular", "Symbol Mask Family Regular"])
        );
        s.execute("select.set", &json!({"ids": [plain.0]})).unwrap();
        assert_eq!(fonts(&mut s, json!({"selectionOnly": true})), json!(["Source Sans 3 Regular"]));
    }

    /// Fonts gives each font's type and its number of uses: the text objects set in it, each once
    /// however many of its runs use the font. The type in a symbol's art counts once however many
    /// instances show it, and the type in an opacity mask once. With Selection Only it counts the
    /// selected type alone. A font that is not installed has an unknown type. The rows, the report
    /// and `fontUses` give the same facts, in the order of `fonts`.
    #[test]
    fn info_fonts_give_each_font_s_type_and_uses() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        let text =
            |s: &mut Session, font: &str, y: f64| id(s.execute("text.create", &json!({"x": 10, "y": y, "text": "Hello", "font": font})).unwrap());
        // Two runs in Source Sans 3 Regular in one text object, a second object in it, and one in Inter.
        let twice = text(&mut s, "Source Sans 3", 20.0);
        s.execute("text.setRangeStyle", &json!({"id": twice.0, "start": 0, "end": 2, "size": 30})).unwrap();
        assert!(matches!(&s.doc().unwrap().doc.node(twice).unwrap().kind, NodeKind::Text(t) if t.runs.len() == 2));
        let other = text(&mut s, "Source Sans 3", 50.0);
        text(&mut s, "Inter", 80.0);
        text(&mut s, "Qx Absent Family", 110.0);
        // A symbol whose art holds type in Inter, shown by two instances, and a mask holding type in Inter.
        let in_symbol = text(&mut s, "Inter", 140.0);
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
        s.execute("symbol.place", &json!({"name": "Mark", "x": 100, "y": 100})).unwrap();
        let masked = id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
        let in_mask = text(&mut s, "Inter", 170.0);
        s.edit("Mask", |d, _| {
            let art = d.remove(in_mask)?;
            d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
            Ok(())
        })
        .unwrap();
        let i = s.execute("document.info", &json!({"category": "fonts"})).unwrap();
        assert_eq!(i["fonts"], json!(["Inter Regular", "Qx Absent Family Regular", "Source Sans 3 Regular"]));
        assert_eq!(
            i["fontUses"],
            json!([
                {"font": "Inter Regular", "type": "truetype", "uses": 3},
                {"font": "Qx Absent Family Regular", "type": "unknown", "uses": 1},
                {"font": "Source Sans 3 Regular", "type": "truetype", "uses": 2},
            ])
        );
        assert_eq!(
            i["sections"][0]["rows"],
            json!([
                ["Inter Regular", "TrueType; 3 uses"],
                ["Qx Absent Family Regular", "unknown type; 1 use"],
                ["Source Sans 3 Regular", "TrueType; 2 uses"],
            ])
        );
        let report = s.execute("document.info", &json!({"category": "fonts", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(report.contains("\nFONTS\nInter Regular: TrueType; 3 uses\nQx Absent Family Regular: unknown type; 1 use\n"), "{report}");
        // Selection Only: the selected type's fonts and uses.
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "fonts"})).unwrap();
        assert_eq!(i["fontUses"], json!([{"font": "Source Sans 3 Regular", "type": "truetype", "uses": 1}]));
        assert_eq!(i["sections"][0]["rows"], json!([["Source Sans 3 Regular", "TrueType; 1 use"]]));
        s.execute("select.none", &json!({})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "fonts"})).unwrap();
        assert_eq!((i["fontUses"].clone(), i["sections"][0]["rows"].clone()), (json!([]), json!([])));
    }

    /// Type set in a composite font counts as a use of the fonts of the parts its characters fall
    /// in, as Find Font lists them, not of the composite font's name.
    #[test]
    fn info_fonts_count_the_parts_of_a_composite_font() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let font = json!({"name": "DI Uses Composite", "parts": {
            "kanji": {"font": "Source Sans 3"},
            "roman": {"font": "JetBrains Mono"},
            "numerals": {"font": "Inter"},
        }});
        s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab1", "font": "DI Uses Composite"})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "12", "font": "DI Uses Composite"})).unwrap();
        let i = s.execute("document.info", &json!({"category": "fonts"})).unwrap();
        assert_eq!(i["fonts"], json!(["Inter Regular", "JetBrains Mono Regular"]));
        assert_eq!(
            i["fontUses"],
            json!([
                {"font": "Inter Regular", "type": "truetype", "uses": 2},
                {"font": "JetBrains Mono Regular", "type": "truetype", "uses": 1},
            ])
        );
    }

    /// Document Info › Objects gives the paths' total length in the document's units (#1958): an
    /// open line, a closed rectangle's perimeter and a compound path's pieces count, a guide doesn't.
    #[test]
    fn info_gives_the_paths_total_length() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400, "units": "Millimeters"})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 72, "y2": 0})).unwrap()["id"].clone();
        let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 20})).unwrap()["id"].clone();
        let length = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["pathLength"].as_f64().unwrap();
        assert!((length(&mut s, json!({})) - 132.0).abs() < 1e-6);
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        assert!((length(&mut s, json!({"selectionOnly": true})) - 72.0).abs() < 1e-6);
        let rows = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([["Paths", "1"], ["Path Length", "25.4 mm"]]));
        // A compound path's pieces are paths: their lengths count.
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [rect, other]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        assert!((length(&mut s, json!({"selectionOnly": true})) - 80.0).abs() < 1e-6);
        // Nothing with no paths, and no length row.
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(length(&mut s, json!({"selectionOnly": true})), 0.0);
    }

    /// Document Info › Objects gives the paths' total area in the document's units: an open line
    /// counts 0, a closed rectangle encloses its area, and a compound path's holes are subtracted.
    #[test]
    fn info_gives_the_paths_total_area() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400, "units": "Points"})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 72, "y2": 0})).unwrap()["id"].clone();
        let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 20})).unwrap()["id"].clone();
        let area = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["pathArea"].as_f64().unwrap();
        // The rectangle encloses 200 pt²; the open line encloses 0.
        assert!((area(&mut s, json!({})) - 200.0).abs() < 1e-6);
        // An open line selected: pathArea is 0, so no "Path Area" row is inserted.
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
        let rows = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([["Paths", "1"], ["Path Length", "72 pt"]]));
        // The rectangle selected: "Path Area" row follows "Path Length".
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();
        assert!((area(&mut s, json!({"selectionOnly": true})) - 200.0).abs() < 1e-6);
        let rows = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([["Paths", "1"], ["Path Length", "60 pt"], ["Path Area", "200 pt²"]]));
        // A compound path's pieces are paths: their areas count.
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [rect, other]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        assert!((area(&mut s, json!({"selectionOnly": true})) - 225.0).abs() < 1e-6);
        // A compound path (a 10x10 outer contour with a 6x6 inner hole) subtracts the hole:
        let mut s2 = Session::new();
        s2.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points"})).unwrap();
        let outer = s2.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
        let inner = s2.execute("shape.rectangle", &json!({"x": 12, "y": 12, "width": 6, "height": 6})).unwrap()["id"].clone();
        s2.execute("select.set", &json!({"ids": [outer, inner]})).unwrap();
        let cp1 = s2.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        assert!((area(&mut s2, json!({"selectionOnly": true})) - 64.0).abs() < 1e-6);
        // A nested compound path (cp1 compounded with another disjoint 5x5 rectangle) does not double-count cp1:
        let extra = s2.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 5, "height": 5})).unwrap()["id"].clone();
        s2.execute("select.set", &json!({"ids": [cp1, extra]})).unwrap();
        s2.execute("object.compoundPath.make", &json!({})).unwrap();
        assert!((area(&mut s2, json!({"selectionOnly": true})) - 89.0).abs() < 1e-6);
        // A guide path is left out.
        let guide = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind {
            *g = true;
        }
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
        // A compound path whose members are guides is left out.
        let g1 = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let g2 = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(g1)).unwrap().kind {
            *g = true;
        }
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(g2)).unwrap().kind {
            *g = true;
        }
        s.execute("select.set", &json!({"ids": [g1, g2]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
        // Nothing with no paths, and no area row.
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
    }

    /// The area pass normalizes every closed path, so `document.info` leaves it out (`pathArea`
    /// null) for a request that does not cover the Objects category or turns it off, and still
    /// gives it for Objects and for every category.
    #[test]
    fn info_works_out_the_path_area_only_for_the_objects_category() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 20})).unwrap();
        let area = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["pathArea"].as_f64();
        assert!(area(&mut s, json!({})).is_some_and(|a| a > 0.0));
        assert!(area(&mut s, json!({"category": "objects"})).is_some_and(|a| a > 0.0));
        assert_eq!(area(&mut s, json!({"category": "fonts"})), None);
        assert_eq!(area(&mut s, json!({"pathArea": false})), None);
        // Without the area, Objects has no Path Area row and keeps its other rows.
        let rows = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["sections"][0]["rows"].clone();
        let without = rows(&mut s, json!({"category": "objects", "pathArea": false}));
        let with = rows(&mut s, json!({"category": "objects"}));
        assert!(without.as_array().unwrap().iter().all(|r| r[0] != "Path Area"), "{without}");
        assert!(with.as_array().unwrap().iter().any(|r| r[0] == "Path Area"), "{with}");
        assert_eq!(with.as_array().unwrap().len(), without.as_array().unwrap().len() + 1);
    }

    /// A selection containing both a compound and its member counts the member once; selecting
    /// only the member still reports that path's area.
    #[test]
    fn info_path_area_counts_selected_compound_members_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let p = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let q = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [p, q]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let st = s.doc_mut().unwrap();
        let NodeKind::Compound { children, .. } = &st.doc.node(NodeId(compound)).unwrap().kind else { panic!("not a compound path") };
        let member = children.iter().find(|child| child.id.0 == p).unwrap().id;
        let area = |s: &mut Session| s.execute("document.info", &json!({"selectionOnly": true})).unwrap()["pathArea"].as_f64().unwrap();
        let picked = s.execute("select.set", &json!({"ids": [member.0]})).unwrap();
        assert_eq!(picked["count"], 1);
        assert!((area(&mut s) - 100.0).abs() < 1e-6);
        let picked = s.execute("select.set", &json!({"ids": [member.0, compound]})).unwrap();
        assert_eq!(picked["count"], 2);
        assert!((area(&mut s) - 125.0).abs() < 1e-6);
    }

    /// Document Info › Brushes lists the brushes the art's strokes use, each once with its type, and
    /// leaves out the Brushes panel's brushes no art uses (`panelBrushNames` lists those). With
    /// Selection Only it lists the brushes the selected objects' strokes use.
    #[test]
    fn info_lists_the_brushes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let panel: Vec<Value> =
            s.execute("brush.list", &json!({})).unwrap()["brushes"].as_array().unwrap().iter().map(|b| b["name"].clone()).collect();
        let brushes = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap();
        // No art uses a brush: the category is empty.
        let i = brushes(&mut s, json!({"category": "brushes"}));
        assert_eq!((i["brushNames"].clone(), i["brushes"].clone(), i["panelBrushNames"].clone()), (json!([]), json!([]), json!(panel)));
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("brushes"), Some("Brushes")));
        assert_eq!(i["sections"][0]["rows"], json!([]));
        let a = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let b = s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let c = s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("brush.apply", &json!({"ids": [a], "name": "Charcoal"})).unwrap();
        s.execute("brush.apply", &json!({"ids": [b], "name": "Dots"})).unwrap();
        s.execute("brush.apply", &json!({"ids": [c], "name": "Charcoal"})).unwrap();
        // The whole document: the two brushes the art uses, each once, with their types; "3 pt. Round" (a Calligraphic
        // brush in the panel) is left out.
        let i = brushes(&mut s, json!({"category": "brushes"}));
        assert_eq!(i["brushNames"], json!(["Charcoal", "Dots"]));
        assert_eq!(i["brushes"], json!([{"name": "Charcoal", "type": "art"}, {"name": "Dots", "type": "scatter"}]));
        assert_eq!(i["sections"][0]["rows"], json!([["Charcoal", "Art Brush"], ["Dots", "Scatter Brush"]]));
        assert!(panel.contains(&json!("3 pt. Round")) && i["panelBrushNames"] == json!(panel));
        let text = brushes(&mut s, json!({"category": "brushes", "format": "text"}))["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nBRUSHES\nCharcoal: Art Brush\nDots: Scatter Brush\n") && !text.contains("3 pt. Round"), "{text}");
        assert!(!text.contains("OBJECTS"), "{text}");
        // Selection Only: the brushes the selected objects' strokes use.
        let selected = |s: &mut Session| brushes(s, json!({"selectionOnly": true, "category": "brushes"}));
        s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
        assert_eq!(selected(&mut s)["brushNames"], json!(["Charcoal", "Dots"]));
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        let i = selected(&mut s);
        assert_eq!(
            (i["brushes"].clone(), i["sections"][0]["rows"].clone()),
            (json!([{"name": "Dots", "type": "scatter"}]), json!([["Dots", "Scatter Brush"]]))
        );
        let text = brushes(&mut s, json!({"selectionOnly": true, "category": "brushes", "format": "text"}))["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nBRUSHES\nDots: Scatter Brush\n") && !text.contains("Charcoal"), "{text}");
        // A stroke without a brush lists none.
        let plain = s.execute("shape.rectangle", &json!({"x": 60, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [plain]})).unwrap();
        assert_eq!(selected(&mut s)["brushNames"], json!([]));
    }

    /// Document Info › Brushes leaves out brushes on strokes that draw nothing (hidden, at an
    /// opacity of 0, with no width or paint, a guide's, a compound path member's, a path's with no segment, type's that
    /// draws no characters, a group's own), lists a brush the Brushes panel does
    /// not hold with no type, and gives a name two panel brushes share the type the renderer uses.
    #[test]
    fn info_brushes_skip_undrawn_strokes_and_name_missing_brushes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let square = |s: &mut Session, x: f64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
        };
        let (hidden, thin, guide, missing) = (square(&mut s, 0.0), square(&mut s, 20.0), square(&mut s, 40.0), square(&mut s, 60.0));
        let (empty, faint) = (square(&mut s, 80.0), square(&mut s, 200.0));
        s.execute("brush.apply", &json!({"ids": [hidden, thin, guide, missing, empty, faint], "name": "Charcoal"})).unwrap();
        let (p, q) = (square(&mut s, 100.0), square(&mut s, 120.0));
        s.execute("select.set", &json!({"ids": [p, q]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        // A compound path's member: the compound path's own stroke draws it.
        let NodeKind::Compound { children, .. } = &mut d.node_mut(NodeId(compound)).unwrap().kind else { panic!("not a compound path") };
        let member = &mut std::sync::Arc::make_mut(&mut children[0]).appearance;
        member.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        member.stroke_mut().unwrap().brush = Some("Dots".into());
        d.node_mut(NodeId(hidden)).unwrap().appearance.stroke_mut().unwrap().visible = false;
        d.node_mut(NodeId(thin)).unwrap().appearance.stroke_mut().unwrap().width = 0.0;
        // A stroke at an opacity of 0 draws nothing.
        d.node_mut(NodeId(faint)).unwrap().appearance.stroke_mut().unwrap().opacity = 0.0;
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind {
            *g = true;
        }
        // A path with no segment: its stroke follows nothing.
        if let NodeKind::Path { path, .. } = &mut d.node_mut(NodeId(empty)).unwrap().kind {
            *path = craft_geom::PathData::default();
        }
        d.node_mut(NodeId(missing)).unwrap().appearance.stroke_mut().unwrap().brush = Some("Gone".into());
        let i = s.execute("document.info", &json!({"category": "brushes"})).unwrap();
        assert_eq!(i["brushes"], json!([{"name": "Gone", "type": null}]));
        assert_eq!(i["sections"][0]["rows"], json!([["Gone", "missing from the Brushes panel"]]));
        // A stroke with no paint draws nothing.
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(NodeId(missing)).unwrap().appearance.stroke_mut().unwrap().paint = Paint::None;
        assert_eq!(s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushes"], json!([]));
        // Two panel brushes with one name: the type is the one the renderer draws with, the first one's.
        let twin = square(&mut s, 140.0);
        s.execute("brush.apply", &json!({"ids": [twin], "name": "Charcoal"})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut lib = vectorcraft_brush::library(d);
        let kinds: Vec<vectorcraft_brush::BrushKind> =
            ["Charcoal", "Dots"].iter().map(|n| lib.iter().find(|b| b.name == *n).unwrap().kind.clone()).collect();
        lib.extend(kinds.into_iter().map(|kind| vectorcraft_brush::Brush { name: "Twin".into(), kind }));
        vectorcraft_brush::store(d, &lib);
        d.node_mut(NodeId(twin)).unwrap().appearance.stroke_mut().unwrap().brush = Some("Twin".into());
        assert_eq!(s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushes"], json!([{"name": "Twin", "type": "art"}]));
        // Type: a brushed stroke on drawn characters is listed, one on spaces alone is not.
        let blank = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "  "})).unwrap()["id"].as_u64().unwrap();
        let word = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        for (id, name) in [(blank, "Dots"), (word, "Arrow")] {
            let ap = &mut d.node_mut(NodeId(id)).unwrap().appearance;
            ap.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
            ap.stroke_mut().unwrap().brush = Some(name.into());
        }
        let names = s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushNames"].clone();
        assert_eq!(names, json!(["Twin", "Arrow"]));
        // A group's own stroke: the group draws its members.
        let (m1, m2) = (square(&mut s, 160.0), square(&mut s, 180.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let ap = &mut d.node_mut(NodeId(group)).unwrap().appearance;
        ap.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        ap.stroke_mut().unwrap().brush = Some("Leaves".into());
        let names = s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushNames"].clone();
        assert_eq!(names, json!(["Twin", "Arrow"]));
    }

    /// Document Info › Repeat Objects lists each Repeat object by name with its kind and the number
    /// of instances it makes (for a grid, its rows and columns, followed by the number it draws when
    /// that is fewer), one in a group included. With Selection Only it lists the Repeat objects in
    /// the selection, each once when the selection holds a group and a Repeat object inside it.
    #[test]
    fn info_lists_the_repeat_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let (a, b, c, d) = (square(&mut s, 0.0), square(&mut s, 100.0), square(&mut s, 200.0), square(&mut s, 300.0));
        let radial = s.execute("object.repeat.radial", &json!({"ids": [a], "instances": 6})).unwrap()["id"].clone();
        let grid = s.execute("object.repeat.grid", &json!({"ids": [b], "rows": 2, "cols": 1})).unwrap()["id"].clone();
        s.execute("layer.setProps", &json!({"id": grid, "name": "Tiles"})).unwrap();
        let mirror = s.execute("object.repeat.mirror", &json!({"ids": [c]})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [mirror, d]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        let i = s.execute("document.info", &json!({"category": "repeats"})).unwrap();
        assert_eq!(
            i["repeatObjects"],
            json!([
                {"id": radial, "name": "<Radial Repeat>", "type": "radial", "instances": 6},
                {"id": grid, "name": "Tiles", "type": "grid", "rows": 2, "cols": 1, "instances": 2},
                {"id": mirror, "name": "<Mirror Repeat>", "type": "mirror", "instances": 2},
            ])
        );
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("repeats"), Some("Repeat Objects")));
        assert_eq!(
            i["sections"][0]["rows"],
            json!([
                ["<Radial Repeat>", "Radial Repeat, 6 instances"],
                ["Tiles", "Grid Repeat, 2 rows × 1 column"],
                ["<Mirror Repeat>", "Mirror Repeat, 2 instances"],
            ])
        );
        let names = |s: &mut Session| -> Vec<Value> {
            let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "repeats"})).unwrap();
            i["repeatObjects"].as_array().unwrap().iter().map(|r| r["name"].clone()).collect()
        };
        s.execute("select.set", &json!({"ids": [grid, group]})).unwrap();
        assert_eq!(names(&mut s), ["Tiles", "<Mirror Repeat>"]);
        // A selection that holds the group and the Repeat object inside it lists that object once.
        for ids in [json!([group, mirror]), json!([mirror, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            assert_eq!(names(&mut s), ["<Mirror Repeat>"], "{ids}");
        }
        s.execute("select.set", &json!({"ids": [radial]})).unwrap();
        assert_eq!(names(&mut s), ["<Radial Repeat>"]);
        s.execute("select.set", &json!({"ids": [d]})).unwrap();
        assert!(names(&mut s).is_empty());
        let text = s.execute("document.info", &json!({"category": "repeats", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nREPEAT OBJECTS\n<Radial Repeat>: Radial Repeat, 6 instances\nTiles: Grid Repeat, 2 rows × 1 column\n"), "{text}");
        assert!(!text.contains("\nOBJECTS\n"), "{text}");
        // A radial of 1,000 copies of a 500 × 500 grid draws one copy within the instance budget,
        // and Document Info reports 1 instance.
        let e = square(&mut s, 350.0);
        let big = s.execute("object.repeat.grid", &json!({"ids": [e], "rows": 500, "cols": 500})).unwrap()["id"].clone();
        let outer = s.execute("object.repeat.radial", &json!({"ids": [big], "instances": 1000})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [outer]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "repeats"})).unwrap();
        assert_eq!((i["repeatObjects"][0]["id"].clone(), i["repeatObjects"][0]["instances"].clone()), (outer, json!(1)));
        assert_eq!((i["repeatObjects"][1]["id"].clone(), i["repeatObjects"][1]["instances"].clone()), (big, json!(250_000)));
        assert_eq!(i["sections"][0]["rows"][0], json!(["<Radial Repeat>", "Radial Repeat, 1 instance"]));
        // A 500 × 500 grid of a mirror draws 125,000 copies within the budget, and its row gives
        // that number after its rows and columns.
        let f = square(&mut s, 380.0);
        let pair = s.execute("object.repeat.mirror", &json!({"ids": [f]})).unwrap()["id"].clone();
        let tiles = s.execute("object.repeat.grid", &json!({"ids": [pair], "rows": 500, "cols": 500})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [tiles]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "repeats"})).unwrap();
        assert_eq!((i["repeatObjects"][0]["id"].clone(), i["repeatObjects"][0]["instances"].clone()), (tiles, json!(125_000)));
        assert_eq!(i["sections"][0]["rows"][0], json!(["<Grid Repeat>", "Grid Repeat, 500 rows × 500 columns, 125000 instances"]));
    }

    /// Document Info › Pattern Objects lists each object filled or stroked with a pattern once,
    /// with the patterns it uses, one in a group and a type object whose characters use a pattern
    /// included; a pattern no art uses adds no row, and Objects counts the listed objects. With
    /// Selection Only it lists the patterned objects in the selection, and the report writes the
    /// same rows.
    #[test]
    fn info_lists_the_pattern_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let tile = square(&mut s, 0.0);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
        let spare = square(&mut s, 20.0);
        s.execute("object.pattern.make", &json!({"ids": [spare], "name": "Unused", "edit": false})).unwrap();
        let (a, b, c) = (square(&mut s, 100.0), square(&mut s, 200.0), square(&mut s, 300.0));
        s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Dots"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "swatch": "Dots"})).unwrap();
        s.execute("layer.setProps", &json!({"id": a, "name": "Both"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "swatch": "Dots"})).unwrap();
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        // A type object whose characters are filled with the pattern.
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "swatch": "Dots"})).unwrap();
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        // A hidden pattern fill and a pattern stroke with no width paint nothing, so neither object is listed.
        let (d, e) = (square(&mut s, 100.0), square(&mut s, 200.0));
        s.execute("paint.setStroke", &json!({"ids": [d], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [d], "swatch": "Dots"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [d], "index": 0, "visible": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [e], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [e], "swatch": "Dots"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [e], "index": 1, "weight": 0})).unwrap();
        // Nor does a pattern fill at an opacity of 0.
        let clear = square(&mut s, 220.0);
        s.execute("paint.setStroke", &json!({"ids": [clear], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [clear], "swatch": "Dots"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [clear], "index": 0, "opacity": 0})).unwrap();
        // A type object with no characters paints nothing either.
        let empty = s.execute("text.create", &json!({"x": 0, "y": 300, "text": ""})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [empty], "swatch": "Dots"})).unwrap();
        // Its own fill (a copy of its characters' pattern fill) paints on its characters, so it paints nothing.
        s.execute("appearance.addFill", &json!({"ids": [empty]})).unwrap();
        // Nor does type of only spaces and a line break, or a guide made from a patterned path.
        let blank = s.execute("text.create", &json!({"x": 0, "y": 320, "text": " \n"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [blank], "swatch": "Dots"})).unwrap();
        let guide = square(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"ids": [guide], "swatch": "Dots"})).unwrap();
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        // Nor does a compound path's member's own pattern fill: the compound path's own fill paints it.
        let (m1, m2) = (square(&mut s, 320.0), square(&mut s, 340.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [compound], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [compound], "none": true})).unwrap();
        let node = |s: &Session, id: &Value| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
        let (member, paint) = (node(&s, &compound).children().unwrap()[0].id, node(&s, &a).appearance);
        // Nor does an image's pattern fill without an effect that gives it a shape.
        let pic = square(&mut s, 360.0);
        s.execute("select.set", &json!({"ids": [pic]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        let image = s.doc().unwrap().selection.objects[0];
        s.edit("own paint", |d, _| {
            d.node_mut(member).unwrap().appearance = paint.clone();
            d.node_mut(image).unwrap().appearance = paint;
            Ok(())
        })
        .unwrap();
        // Underlined spaces draw a bar in the pattern, so that type object is listed.
        let bar = s.execute("text.create", &json!({"x": 0, "y": 340, "text": "  "})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [bar], "swatch": "Dots"})).unwrap();
        s.execute("select.set", &json!({"ids": [bar]})).unwrap();
        s.execute("text.setFormat", &json!({"underline": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": bar, "name": "Bar"})).unwrap();
        // A list marker set in an inline graphic's run draws in that run's pattern, so that type object is listed.
        s.execute("shape.ellipse", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
        s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let listed = s.execute("text.create", &json!({"x": 0, "y": 360, "text": ""})).unwrap()["id"].clone();
        s.execute("text.insertInline", &json!({"id": listed, "at": 0, "symbol": "Mark"})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [listed], "list": "bullet"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [listed], "swatch": "Dots"})).unwrap();
        s.execute("layer.setProps", &json!({"id": listed, "name": "Listed"})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            i["patternObjects"],
            json!([
                {"id": a, "name": "Both", "patterns": ["Dots"]},
                {"id": b, "name": "<Rectangle>", "patterns": ["Dots"]},
                {"id": t, "name": "Type", "patterns": ["Dots"]},
                {"id": bar, "name": "Bar", "patterns": ["Dots"]},
                {"id": listed, "name": "Listed", "patterns": ["Dots"]},
            ])
        );
        assert_eq!(i["patternNames"], json!(["Dots"]));
        // Objects counts the objects that Pattern Objects lists.
        assert_eq!(i["objects"]["patterns"].as_u64(), Some(5), "{}", i["objects"]);
        s.execute("select.set", &json!({"ids": [d, e, clear, empty, blank, guide, compound, image.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["patterns"].is_null() && i["patternObjects"] == json!([]), "{}", i["objects"]);
        let i = s.execute("document.info", &json!({"category": "patterns"})).unwrap();
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("patterns"), Some("Pattern Objects")));
        assert_eq!(
            i["sections"][0]["rows"],
            json!([["Both", "Dots"], ["<Rectangle>", "Dots"], ["Type", "Dots"], ["Bar", "Dots"], ["Listed", "Dots"]])
        );
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "patterns"})).unwrap();
        assert_eq!(i["sections"][0]["rows"], json!([["<Rectangle>", "Dots"]]));
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "patterns"})).unwrap();
        assert_eq!((i["sections"][0]["rows"].clone(), i["patternNames"].clone()), (json!([["Type", "Dots"]]), json!(["Dots"])));
        let text = s.execute("document.info", &json!({"category": "patterns", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nPATTERN OBJECTS\nBoth: Dots\n<Rectangle>: Dots\nType: Dots\nBar: Dots\nListed: Dots\n"), "{text}");
        assert!(!text.contains("Unused"), "{text}");
    }

    /// Document Info › Gradient Objects lists each object filled or stroked with a gradient once,
    /// with the gradients it uses (a linked swatch by name, else the gradient's kind), one in a
    /// group and a type object whose characters use a gradient included; a gradient swatch no art
    /// uses adds no row, paint that draws nothing is left out by the rules Pattern Objects follows,
    /// and Objects counts the listed objects. With Selection Only it lists the objects in the
    /// selection, each once, and the report writes the same rows.
    #[test]
    fn info_lists_the_gradient_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let ramp = |kind: &str| json!({"kind": kind, "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("swatch.new", &json!({"name": "Ramp", "gradient": ramp("linear")})).unwrap();
        s.execute("swatch.new", &json!({"name": "Spare", "gradient": ramp("radial")})).unwrap();
        let (a, b, c, f) = (square(&mut s, 100.0), square(&mut s, 200.0), square(&mut s, 300.0), square(&mut s, 0.0));
        s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Ramp"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "gradient": ramp("linear")})).unwrap();
        s.execute("layer.setProps", &json!({"id": a, "name": "Both"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "gradient": ramp("radial")})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [f], "gradient": ramp("freeform")})).unwrap();
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        // A type object whose characters are filled with the gradient.
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "swatch": "Ramp"})).unwrap();
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        // A hidden gradient fill and a gradient stroke with no width paint nothing, so neither object is listed.
        let (d, e) = (square(&mut s, 100.0), square(&mut s, 200.0));
        s.execute("paint.setStroke", &json!({"ids": [d], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [d], "swatch": "Ramp"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [d], "index": 0, "visible": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [e], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [e], "gradient": ramp("linear")})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [e], "index": 1, "weight": 0})).unwrap();
        // Type with no characters, or of only spaces and a line break, paints nothing, and neither
        // does a guide made from a path with a gradient.
        let empty = s.execute("text.create", &json!({"x": 0, "y": 300, "text": ""})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [empty], "swatch": "Ramp"})).unwrap();
        s.execute("appearance.addFill", &json!({"ids": [empty]})).unwrap();
        let blank = s.execute("text.create", &json!({"x": 0, "y": 320, "text": " \n"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [blank], "swatch": "Ramp"})).unwrap();
        let guide = square(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"ids": [guide], "swatch": "Ramp"})).unwrap();
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        // Nor does a compound path's member's own gradient fill, or an image's gradient fill
        // without an effect that gives it a shape.
        let (m1, m2) = (square(&mut s, 320.0), square(&mut s, 340.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [compound], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [compound], "none": true})).unwrap();
        let node = |s: &Session, id: &Value| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
        let (member, paint) = (node(&s, &compound).children().unwrap()[0].id, node(&s, &a).appearance);
        let pic = square(&mut s, 360.0);
        s.execute("select.set", &json!({"ids": [pic]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        let image = s.doc().unwrap().selection.objects[0];
        s.edit("own paint", |d, _| {
            d.node_mut(member).unwrap().appearance = paint.clone();
            d.node_mut(image).unwrap().appearance = paint;
            Ok(())
        })
        .unwrap();
        // Underlined spaces draw a bar in the gradient, so that type object is listed.
        let bar = s.execute("text.create", &json!({"x": 0, "y": 340, "text": "  "})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [bar], "swatch": "Ramp"})).unwrap();
        s.execute("select.set", &json!({"ids": [bar]})).unwrap();
        s.execute("text.setFormat", &json!({"underline": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": bar, "name": "Bar"})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            i["gradientObjects"],
            json!([
                {"id": a, "name": "Both", "gradients": ["Ramp", "Linear gradient"], "kinds": [null, "linear"]},
                {"id": b, "name": "<Rectangle>", "gradients": ["Radial gradient"], "kinds": ["radial"]},
                {"id": f, "name": "<Rectangle>", "gradients": ["Freeform gradient"], "kinds": ["freeform"]},
                {"id": t, "name": "Type", "gradients": ["Ramp"], "kinds": [null]},
                {"id": bar, "name": "Bar", "gradients": ["Ramp"], "kinds": [null]},
            ])
        );
        assert_eq!(i["gradientNames"], json!(["Freeform gradient", "Linear gradient", "Radial gradient", "Ramp"]));
        // Objects counts the objects that Gradient Objects lists.
        assert_eq!(i["objects"]["gradients"].as_u64(), Some(5), "{}", i["objects"]);
        s.execute("select.set", &json!({"ids": [d, e, empty, blank, guide, compound, image.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["gradients"].is_null() && i["gradientObjects"] == json!([]), "{}", i["objects"]);
        let i = s.execute("document.info", &json!({"category": "gradients"})).unwrap();
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("gradients"), Some("Gradient Objects")));
        assert_eq!(
            i["sections"][0]["rows"],
            json!([
                ["Both", "Ramp, Linear gradient"],
                ["<Rectangle>", "Radial gradient"],
                ["<Rectangle>", "Freeform gradient"],
                ["Type", "Ramp"],
                ["Bar", "Ramp"]
            ])
        );
        // A selection that holds the group and the object inside it lists that object once.
        for ids in [json!([group, b]), json!([b, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "gradients"})).unwrap();
            assert_eq!(i["sections"][0]["rows"], json!([["<Rectangle>", "Radial gradient"]]), "{ids}");
            assert_eq!(i["objects"]["gradients"].as_u64(), Some(1), "{ids}");
        }
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "gradients"})).unwrap();
        assert_eq!((i["sections"][0]["rows"].clone(), i["gradientNames"].clone()), (json!([["Type", "Ramp"]]), json!(["Ramp"])));
        let text = s.execute("document.info", &json!({"category": "gradients", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(
            text.contains("\nGRADIENT OBJECTS\nBoth: Ramp, Linear gradient\n<Rectangle>: Radial gradient\n<Rectangle>: Freeform gradient\nType: Ramp\nBar: Ramp\n"),
            "{text}"
        );
        assert!(!text.contains("Spare"), "{text}");
    }

    /// Document Info › Spot Color Objects lists each object filled or stroked with a spot color once,
    /// with the spot colors it uses, as a solid color or in a gradient's stops, one in a group and a
    /// type object whose characters use one included. A spot swatch no art uses adds no row; a
    /// process color that looks the same, Registration and a tint of 0 are not spot colors; paint
    /// that draws nothing is left out by the rules Pattern Objects follows; and Objects counts the
    /// listed objects. With Selection Only it lists the objects in the selection, each once, and the
    /// report writes the same rows.
    #[test]
    fn info_lists_the_spot_color_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        // An empty document lists none.
        let i = s.execute("document.info", &json!({"category": "spotColors"})).unwrap();
        assert_eq!((i["spotObjects"].clone(), i["spotColorNames"].clone(), i["spotColors"].clone()), (json!([]), json!([]), json!([])));
        assert!(i["objects"]["spots"].is_null() && i["sections"][0]["rows"] == json!([]), "{i}");
        let text = s.execute("document.info", &json!({"category": "spotColors", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nSPOT COLOR OBJECTS\nNone\n"), "{text}");
        let ink = |c: f64| json!({"model": "cmyk", "c": c, "m": 0.5, "y": 0.0, "k": 0.0});
        s.execute("swatch.new", &json!({"name": "Ink", "color": ink(1.0), "spot": true})).unwrap();
        s.execute("swatch.new", &json!({"name": "Gold", "color": ink(0.2), "spot": true})).unwrap();
        s.execute("swatch.new", &json!({"name": "Spare", "color": ink(0.4), "spot": true})).unwrap();
        // A global process color of the same color as Ink.
        s.execute("swatch.new", &json!({"name": "Look", "color": ink(1.0), "global": true})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let ramp = |a: &str, b: &str| json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000", "swatch": a}, {"offset": 1, "color": "#fff", "swatch": b}]});
        let (a, b, c, f, g, h) =
            (square(&mut s, 0.0), square(&mut s, 20.0), square(&mut s, 40.0), square(&mut s, 60.0), square(&mut s, 80.0), square(&mut s, 100.0));
        s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "swatch": "Gold", "tint": 40})).unwrap();
        s.execute("layer.setProps", &json!({"id": a, "name": "Both"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [b], "swatch": "Look"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "swatch": "Ink", "tint": 50})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [c], "swatch": "Ink", "tint": 0})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [f], "gradient": ramp("Gold", "Look")})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [g], "gradient": ramp("Look", "Look")})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [h], "swatch": "[Registration]"})).unwrap();
        for id in [&c, &g, &h] {
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        // A type object whose characters are filled with a spot color.
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [t], "none": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        // A hidden spot fill and a spot stroke with no width paint nothing, so neither object is listed.
        let (d, e) = (square(&mut s, 120.0), square(&mut s, 140.0));
        s.execute("paint.setStroke", &json!({"ids": [d], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [d], "swatch": "Ink"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [d], "index": 0, "visible": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [e], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [e], "swatch": "Ink"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [e], "index": 1, "weight": 0})).unwrap();
        // Type with no characters, or of only spaces and a line break, paints nothing, and neither
        // does a guide made from a path with a spot color.
        let empty = s.execute("text.create", &json!({"x": 0, "y": 300, "text": ""})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [empty], "swatch": "Ink"})).unwrap();
        s.execute("appearance.addFill", &json!({"ids": [empty]})).unwrap();
        let blank = s.execute("text.create", &json!({"x": 0, "y": 320, "text": " \n"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [blank], "swatch": "Ink"})).unwrap();
        let guide = square(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"ids": [guide], "swatch": "Ink"})).unwrap();
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        // Nor does a compound path's member's own spot fill, or an image's spot fill without an
        // effect that gives it a shape.
        let (m1, m2) = (square(&mut s, 320.0), square(&mut s, 340.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [compound], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [compound], "none": true})).unwrap();
        let node = |s: &Session, id: &Value| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
        let (member, paint) = (node(&s, &compound).children().unwrap()[0].id, node(&s, &a).appearance);
        let pic = square(&mut s, 360.0);
        s.execute("select.set", &json!({"ids": [pic]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        let image = s.doc().unwrap().selection.objects[0];
        s.edit("own paint", |d, _| {
            d.node_mut(member).unwrap().appearance = paint.clone();
            d.node_mut(image).unwrap().appearance = paint;
            Ok(())
        })
        .unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            i["spotObjects"],
            json!([
                {"id": a, "name": "Both", "spotColors": ["Ink", "Gold"]},
                {"id": b, "name": "<Rectangle>", "spotColors": ["Ink"]},
                {"id": f, "name": "<Rectangle>", "spotColors": ["Gold"]},
                {"id": t, "name": "Type", "spotColors": ["Ink"]},
            ])
        );
        assert_eq!((i["spotColorNames"].clone(), i["spotColors"].clone()), (json!(["Gold", "Ink"]), json!(["Gold", "Ink"])));
        // Objects counts the objects that Spot Color Objects lists.
        assert_eq!(i["objects"]["spots"].as_u64(), Some(4), "{}", i["objects"]);
        let objects = s.execute("document.info", &json!({"category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert!(objects.as_array().unwrap().contains(&json!(["Spot Color Objects", "4"])), "{objects}");
        s.execute("select.set", &json!({"ids": [c, g, h, d, e, empty, blank, guide, compound, image.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["spots"].is_null() && i["spotObjects"] == json!([]) && i["spotColors"] == json!([]), "{i}");
        let i = s.execute("document.info", &json!({"category": "spotColors"})).unwrap();
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("spotColors"), Some("Spot Color Objects")));
        assert_eq!(i["sections"][0]["rows"], json!([["Both", "Ink, Gold"], ["<Rectangle>", "Ink"], ["<Rectangle>", "Gold"], ["Type", "Ink"]]));
        // A selection that holds the group and the object inside it lists that object once.
        for ids in [json!([group, b]), json!([b, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "spotColors"})).unwrap();
            assert_eq!(i["sections"][0]["rows"], json!([["<Rectangle>", "Ink"]]), "{ids}");
            assert_eq!((i["objects"]["spots"].as_u64(), i["spotColorNames"].clone()), (Some(1), json!(["Ink"])), "{ids}");
        }
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "spotColors"})).unwrap();
        assert_eq!((i["sections"][0]["rows"].clone(), i["spotColors"].clone()), (json!([["Type", "Ink"]]), json!(["Ink"])));
        let text = s.execute("document.info", &json!({"category": "spotColors", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nSPOT COLOR OBJECTS\nBoth: Ink, Gold\n<Rectangle>: Ink\n<Rectangle>: Gold\nType: Ink\n"), "{text}");
        assert!(!text.contains("Spare") && !text.contains("Look"), "{text}");
    }

    /// Spot Color Objects lists a grayscale image colorized with a spot color, and leaves out a
    /// gradient whose stops are all at an opacity of 0, which draws nothing.
    #[test]
    fn spot_color_objects_take_colorized_images_and_skip_clear_gradients() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
        let mut bytes = Vec::new();
        {
            let __dyn: image::DynamicImage = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap());
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| bytes.extend_from_slice(&__b))
        }
        .unwrap();
        let image = s
            .edit("Place", |d, sel| {
                d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(bytes));
                let id = d.alloc_id();
                let im = vectorcraft_doc::ImageObject {
                    key: "gray".into(),
                    width: 2,
                    height: 1,
                    xf: Default::default(),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        assert!(s.doc().unwrap().doc.node(image).unwrap().extras().colorize.is_some());
        let clear = s.execute("shape.rectangle", &json!({"x": 0, "y": 50, "width": 10, "height": 10})).unwrap()["id"].clone();
        let stops =
            json!([{"offset": 0, "color": "#000", "swatch": "Ink", "opacity": 0}, {"offset": 1, "color": "#fff", "swatch": "Ink", "opacity": 0}]);
        s.execute("paint.setFill", &json!({"ids": [clear], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [clear], "none": true})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        let name = s.doc().unwrap().doc.node(image).unwrap().display_name();
        assert_eq!(i["spotObjects"], json!([{"id": image.0, "name": name, "spotColors": ["Ink"]}]), "{i}");
        assert_eq!(i["objects"]["spots"].as_u64(), Some(1), "{}", i["objects"]);
    }

    /// Spot Color Objects leaves out a fill or stroke at an opacity of 0, which prints no ink, and
    /// keeps the object while another of its fills or strokes prints the spot color. Gradient
    /// Objects leaves out a clear gradient fill as well.
    #[test]
    fn spot_color_objects_skip_clear_fills_and_strokes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [rect], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [rect], "swatch": "Ink"})).unwrap();
        let ramp = s.execute("shape.rectangle", &json!({"x": 50, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let stops = json!([{"offset": 0, "color": "#000", "swatch": "Ink"}, {"offset": 1, "color": "#fff", "swatch": "Ink"}]);
        s.execute("paint.setFill", &json!({"ids": [ramp], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ramp], "none": true})).unwrap();
        let items = |s: &Session, id: &Value| s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().appearance.items.clone();
        let spots = |s: &mut Session| {
            let i = s.execute("document.info", &json!({})).unwrap();
            let mut ids: Vec<u64> = i["spotObjects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
            ids.sort_unstable();
            (ids, i["objects"]["spots"].as_u64(), i["objects"]["gradients"].as_u64())
        };
        // The rectangle's fill at an opacity of 0: its stroke still prints the spot color.
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();
        let fill = items(&s, &rect).iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
        s.execute("appearance.setItem", &json!({"index": fill, "opacity": 0})).unwrap();
        assert_eq!(spots(&mut s), (vec![rect.as_u64().unwrap(), ramp.as_u64().unwrap()], Some(2), Some(1)));
        // Every fill and stroke of both objects at an opacity of 0.
        for id in [&rect, &ramp] {
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            for index in 0..items(&s, id).len() {
                s.execute("appearance.setItem", &json!({"index": index, "opacity": 0})).unwrap();
            }
        }
        assert_eq!(spots(&mut s), (vec![], None, None));
    }

    /// Spot Color Objects leaves out a spot color linked only from gradient stops at an opacity of 0
    /// whose stretches all lead to other stops at an opacity of 0 or have no width, while another
    /// part of the gradient draws: an inner stop, an end stop and a stop at the offset of an opaque
    /// stop. A clear stop next to an opaque stop tints the stretch between them, so it stays listed.
    /// Type whose characters draw such a gradient follows the same rule, with and without Selection
    /// Only, and the report writes the same rows.
    #[test]
    fn spot_color_objects_skip_spot_stops_only_in_clear_stretches() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let ink = |c: f64| json!({"model": "cmyk", "c": c, "m": 0.5, "y": 0.0, "k": 0.0});
        for (k, name) in ["Ink", "Near", "Far", "Edge", "Seam"].into_iter().enumerate() {
            s.execute("swatch.new", &json!({"name": name, "color": ink(0.2 * k as f64), "spot": true})).unwrap();
        }
        let stop = |offset: f64, swatch: Option<&str>, opacity: f64| match swatch {
            Some(sw) => json!({"offset": offset, "color": "#000", "swatch": sw, "opacity": opacity}),
            None => json!({"offset": offset, "color": "#fff", "opacity": opacity}),
        };
        let fill = |s: &mut Session, id: &Value, stops: Value| {
            s.execute("paint.setFill", &json!({"ids": [id], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        };
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        // Near borders the opaque Ink stop; Far sits between clear stops; Edge ends the ramp after a
        // clear stop.
        let ramp = square(&mut s, 0.0);
        fill(
            &mut s,
            &ramp,
            json!([stop(0.0, Some("Ink"), 1.0), stop(0.4, Some("Near"), 0.0), stop(0.6, Some("Far"), 0.0), stop(1.0, Some("Edge"), 0.0)]),
        );
        s.execute("layer.setProps", &json!({"id": ramp, "name": "Ramp"})).unwrap();
        // Seam meets the opaque half only at one offset, where nothing between them has width.
        let seam = square(&mut s, 20.0);
        fill(&mut s, &seam, json!([stop(0.0, None, 0.0), stop(0.5, Some("Seam"), 0.0), stop(0.5, None, 1.0), stop(1.0, None, 1.0)]));
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        fill(&mut s, &t, json!([stop(0.0, Some("Ink"), 1.0), stop(0.5, None, 0.0), stop(1.0, Some("Far"), 0.0)]));
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        let check = |s: &mut Session, params: Value| {
            let i = s.execute("document.info", &params).unwrap();
            let listed: Vec<(String, Value)> =
                i["spotObjects"].as_array().unwrap().iter().map(|o| (o["name"].as_str().unwrap().to_string(), o["spotColors"].clone())).collect();
            assert_eq!(listed, vec![("Ramp".to_string(), json!(["Ink", "Near"])), ("Type".to_string(), json!(["Ink"]))], "{params}");
            assert_eq!((i["spotColorNames"].clone(), i["objects"]["spots"].as_u64()), (json!(["Ink", "Near"]), Some(2)), "{params}");
            let rows = i["sections"].as_array().unwrap().iter().find(|c| c["id"] == "spotColors").unwrap()["rows"].clone();
            assert_eq!(rows, json!([["Ramp", "Ink, Near"], ["Type", "Ink"]]), "{params}");
        };
        check(&mut s, json!({}));
        s.execute("select.set", &json!({"ids": [ramp, seam, t]})).unwrap();
        check(&mut s, json!({"selectionOnly": true}));
        let text = s.execute("document.info", &json!({"category": "spotColors", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nSPOT COLOR OBJECTS\nRamp: Ink, Near\nType: Ink\n"), "{text}");
        assert!(!["Far", "Edge", "Seam"].iter().any(|n| text.contains(n)), "{text}");
    }

    /// Gradient Objects leaves out a gradient whose stops are all at an opacity of 0, linked to a
    /// swatch or not, as a fill, a stroke or the fill of type, with and without Selection Only. The
    /// object stays listed for another gradient that draws, and so does one whose gradient has a stop
    /// above an opacity of 0. A freeform gradient follows its own points when it has them, and one
    /// without points or stops (it paints black) stays listed. Objects counts the listed objects.
    #[test]
    fn gradient_objects_skip_gradients_with_only_clear_stops() {
        use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let stop = |offset: f64, opacity: f64| json!({"offset": offset, "color": "#000", "opacity": opacity});
        let ramp = |kind: &str, first: f64, last: f64| json!({"kind": kind, "stops": [stop(0.0, first), stop(1.0, last)]});
        s.execute("swatch.new", &json!({"name": "Glass", "gradient": ramp("linear", 0.0, 0.0)})).unwrap();
        let mut square = |x: f64, name: &str| {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
            s.execute("layer.setProps", &json!({"id": id, "name": name})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
            id
        };
        let [glass, free, both, fade] = [(0.0, "Glass"), (20.0, "Free"), (40.0, "Both"), (60.0, "Fade")].map(|(x, name)| square(x, name));
        let [bare, dots, clear_dots] = [(80.0, "Bare"), (100.0, "Dots"), (120.0, "Clear Dots")].map(|(x, name)| square(x, name));
        s.execute("paint.setFill", &json!({"ids": [glass], "swatch": "Glass"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [free], "gradient": ramp("freeform", 0.0, 0.0)})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [both], "gradient": ramp("linear", 0.0, 0.0)})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [both], "gradient": ramp("radial", 1.0, 1.0)})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [fade], "gradient": ramp("linear", 1.0, 0.0)})).unwrap();
        let clear_type = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [clear_type], "swatch": "Glass"})).unwrap();
        // Freeform gradients without stops, and with a point whose opacity differs from the stops'.
        let freeform = |stops: &[f32], point: Option<f32>| {
            let stop = |&opacity: &f32| GradientStop { opacity, ..GradientStop::new(0.0, Color::BLACK) };
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops.iter().map(stop).collect()));
            g.freeform = point.map(|opacity| Freeform {
                points: vec![FreeformPoint { opacity, ..FreeformPoint::new(craft_geom::Point::ZERO, Color::BLACK) }],
                ..Default::default()
            });
            Paint::Gradient(Box::new(g))
        };
        s.edit("freeform fills", |d, _| {
            for (id, paint) in [(&bare, freeform(&[], None)), (&dots, freeform(&[0.0], Some(1.0))), (&clear_dots, freeform(&[1.0], Some(0.0)))] {
                d.node_mut(NodeId(id.as_u64().unwrap())).unwrap().appearance.set_fill(paint);
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [glass, free, both, fade, bare, dots, clear_dots, clear_type]})).unwrap();
        for selection_only in [false, true] {
            let i = s.execute("document.info", &json!({"selectionOnly": selection_only, "category": "gradients"})).unwrap();
            assert_eq!(
                i["gradientObjects"],
                json!([
                    {"id": both, "name": "Both", "gradients": ["Radial gradient"], "kinds": ["radial"]},
                    {"id": fade, "name": "Fade", "gradients": ["Linear gradient"], "kinds": ["linear"]},
                    {"id": bare, "name": "Bare", "gradients": ["Freeform gradient"], "kinds": ["freeform"]},
                    {"id": dots, "name": "Dots", "gradients": ["Freeform gradient"], "kinds": ["freeform"]},
                ]),
                "selectionOnly {selection_only}"
            );
            assert_eq!(i["gradientNames"], json!(["Freeform gradient", "Linear gradient", "Radial gradient"]), "selectionOnly {selection_only}");
            assert_eq!(i["objects"]["gradients"].as_u64(), Some(4), "selectionOnly {selection_only}: {}", i["objects"]);
            let rows =
                json!([["Both", "Radial gradient"], ["Fade", "Linear gradient"], ["Bare", "Freeform gradient"], ["Dots", "Freeform gradient"]]);
            assert_eq!(i["sections"][0]["rows"], rows, "selectionOnly {selection_only}");
        }
    }

    /// Brushes, Spot Color Objects, Pattern Objects and Gradient Objects leave out a hidden object,
    /// an object at an opacity of 0 and the objects inside a hidden layer or a group at an opacity of
    /// 0, with Selection Only too: their fills, strokes, characters and colorized pixels paint no
    /// color. Objects still counts them.
    #[test]
    fn info_skips_paints_on_hidden_and_clear_objects_and_their_members() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
        let square = |s: &mut Session, x: f64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
        };
        let tile = square(&mut s, 0.0);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
        // A patterned square that stays drawn, an object at an opacity of 0 and a hidden one.
        let (shown, clear, hidden) = (square(&mut s, 20.0), square(&mut s, 40.0), square(&mut s, 60.0));
        s.execute("paint.setFill", &json!({"ids": [shown, clear], "swatch": "Dots"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [hidden], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [shown, clear, hidden], "none": true})).unwrap();
        // A brushed square in a group.
        let (brushed, other) = (square(&mut s, 80.0), square(&mut s, 100.0));
        s.execute("brush.apply", &json!({"ids": [brushed], "name": "Charcoal"})).unwrap();
        s.execute("select.set", &json!({"ids": [brushed, other]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        // Type whose characters are filled with the spot color.
        let word = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [word], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [word], "none": true})).unwrap();
        // A grayscale image colorized with the spot color.
        let mut bytes = Vec::new();
        {
            let __dyn: image::DynamicImage = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap());
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| bytes.extend_from_slice(&__b))
        }
        .unwrap();
        let image = s
            .edit("Place", |d, sel| {
                d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(bytes));
                let id = d.alloc_id();
                let im = vectorcraft_doc::ImageObject {
                    key: "gray".into(),
                    width: 2,
                    height: 1,
                    xf: Default::default(),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        // A square with a gradient on a layer of its own.
        let layer = s.execute("layer.new", &json!({"name": "Back"})).unwrap()["id"].as_u64().unwrap();
        let ramp = square(&mut s, 120.0);
        s.execute(
            "paint.setFill",
            &json!({"ids": [ramp], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]}}),
        )
        .unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ramp], "none": true})).unwrap();
        let listed = |s: &mut Session, p: Value| {
            let i = s.execute("document.info", &p).unwrap();
            let ids = |k: &str| -> Vec<u64> {
                let mut ids: Vec<u64> = i[k].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
                ids.sort_unstable();
                ids
            };
            (i["brushNames"].clone(), ids("spotObjects"), ids("patternObjects"), ids("gradientObjects"), i["objects"].clone())
        };
        // Everything drawn: each object is listed.
        let (brushes, spots, patterns, gradients, before) = listed(&mut s, json!({}));
        assert_eq!(brushes, json!(["Charcoal"]));
        // New squares take the new spot color as their fill, the group's members included.
        assert_eq!((spots, patterns, gradients), (vec![hidden, brushed, other, word, image.0], vec![shown, clear], vec![ramp]));
        s.edit("hide", |d, _| {
            d.node_mut(NodeId(clear)).unwrap().opacity = 0.0;
            d.node_mut(NodeId(hidden)).unwrap().visible = false;
            d.node_mut(NodeId(group)).unwrap().opacity = 0.0;
            d.node_mut(NodeId(word)).unwrap().opacity = 0.0;
            d.node_mut(image).unwrap().opacity = 0.0;
            d.node_mut(NodeId(layer)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        let (brushes, spots, patterns, gradients, after) = listed(&mut s, json!({}));
        assert_eq!((brushes, spots, patterns, gradients), (json!([]), vec![], vec![shown], vec![]));
        // Objects counts the listed objects, and every object as before.
        assert_eq!((after["spots"].clone(), after["patterns"].clone(), after["gradients"].clone()), (Value::Null, json!(1), Value::Null));
        for k in ["paths", "groups", "textObjects", "images"] {
            assert_eq!(after[k], before[k], "{k}: {after}");
        }
        let rows = s.execute("document.info", &json!({"category": "brushes"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([]));
        // Selection Only: an object selected inside a group at an opacity of 0 or a hidden layer paints nothing either.
        s.execute("select.set", &json!({"ids": [brushed, ramp]})).unwrap();
        let (brushes, _, _, gradients, after) = listed(&mut s, json!({"selectionOnly": true}));
        assert_eq!((brushes, gradients, after["paths"].clone()), (json!([]), vec![], json!(2)));
        // Drawn again, the group's brush and the layer's gradient are listed.
        s.edit("show", |d, _| {
            d.node_mut(NodeId(group)).unwrap().opacity = 1.0;
            d.node_mut(NodeId(layer)).unwrap().visible = true;
            Ok(())
        })
        .unwrap();
        let (brushes, _, _, gradients, _) = listed(&mut s, json!({"selectionOnly": true}));
        assert_eq!((brushes, gradients), (json!(["Charcoal"]), vec![ramp]));
    }

    /// Document Info › Objects counts an object with a gradient or a pattern on both its fill and
    /// its stroke once, and with Selection Only a selection that holds a group and an object inside
    /// it counts that object once.
    #[test]
    fn info_counts_each_object_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let tile = square(&mut s, 0.0);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
        let (g, p) = (square(&mut s, 100.0), square(&mut s, 200.0));
        let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("paint.setFill", &json!({"ids": [g], "gradient": gradient})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [g], "gradient": gradient})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [p], "swatch": "Dots"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [p], "swatch": "Dots"})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!((i["objects"]["gradients"].as_u64(), i["objects"]["patterns"].as_u64()), (Some(1), Some(1)), "{}", i["objects"]);
        // A group of the two squares, selected together with one of them.
        s.execute("select.set", &json!({"ids": [g, p]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        for ids in [json!([group, p]), json!([p, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
            let o = &i["objects"];
            assert_eq!(
                (o["paths"].as_u64(), o["groups"].as_u64(), o["gradients"].as_u64(), o["patterns"].as_u64()),
                (Some(2), Some(1), Some(1), Some(1)),
                "{ids}: {o}"
            );
            assert!((i["pathLength"].as_f64().unwrap() - 80.0).abs() < 1e-6, "{ids}: {}", i["pathLength"]);
        }
    }

    /// Document Info › Objects counts two objects that share an id (as a damaged file can hold) as
    /// two, in the whole document and in a selected group that holds both.
    #[test]
    fn info_counts_objects_that_share_an_id() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square = |s: &mut Session, x: f64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
        };
        let (a, b) = (square(&mut s, 0.0), square(&mut s, 100.0));
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(NodeId(b)).unwrap().id = NodeId(a);
        for p in [json!({}), json!({"selectionOnly": true})] {
            let i = s.execute("document.info", &p).unwrap();
            let o = &i["objects"];
            assert_eq!((o["paths"].as_u64(), o["groups"].as_u64()), (Some(2), Some(1)), "{p}: {o}");
            assert!((i["pathLength"].as_f64().unwrap() - 80.0).abs() < 1e-6, "{p}: {}", i["pathLength"]);
        }
    }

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

    /// `document.unitId` names the document's units as Preferences › Units does, beside the English
    /// `units`, and `imageObjects` lists the image objects in the order Embedded Images and Linked
    /// Images list them, with the file a linked one shows (null for an embedded one).
    #[test]
    fn info_exposes_ordered_images_and_unit_id() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.edit("Units", |d, _| {
            d.units = vectorcraft_doc::Unit::Millimeters;
            Ok(())
        })
        .unwrap();
        for x in [0.0, 50.0] {
            let r = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 10})).unwrap()["id"].clone();
            s.execute("select.set", &json!({"ids": [r]})).unwrap();
            s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        }
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!((i["document"]["units"].as_str(), i["document"]["unitId"].as_str()), (Some("Millimeters"), Some("millimeters")));
        let section = |id: &str| i["sections"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["rows"].as_array().unwrap().clone();
        assert!(section("document").iter().any(|r| *r == json!(["Units", "Millimeters"])));
        let embedded = section("embeddedImages");
        let objects = i["imageObjects"].as_array().unwrap();
        assert_eq!(objects.len(), 2, "{objects:?}");
        for (o, r) in objects.iter().zip(&embedded) {
            assert_eq!((o["linked"].clone(), o["file"].clone(), o["name"].clone()), (json!(false), Value::Null, r[0].clone()), "{o}");
            let memory = byte_size(o["memoryBytes"].as_u64().unwrap());
            assert_eq!(r[1], format!("{}; {} × {} px; estimated memory {memory}", o["format"].as_str().unwrap(), o["width"], o["height"]));
        }
        assert!(section("linkedImages").is_empty());
    }

    /// An image object to place: (key, MIME type, linked path, width, height, transform).
    type Placed<'a> = (&'a str, &'a str, Option<&'a str>, u32, u32, Affine);

    /// Image objects `images` placed in a new document, with a blob of `100 + n` bytes of type
    /// `mime` for each new key; their ids in order.
    fn images_in(s: &mut Session, images: &[Placed]) -> Vec<NodeId> {
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.edit("Place", |d, _| {
            let mut ids = vec![];
            for (n, (key, mime, link, width, height, xf)) in images.iter().enumerate() {
                if !d.images.contains_key(*key) {
                    d.images.insert((*key).into(), vectorcraft_doc::ImageBlob::new(*mime, vec![0; 100 + n]));
                }
                let id = d.alloc_id();
                let im = vectorcraft_doc::ImageObject {
                    key: (*key).into(),
                    width: *width,
                    height: *height,
                    xf: *xf,
                    link: link.map(vectorcraft_doc::LinkInfo::new),
                    placement: Default::default(),
                    pixels: None,
                };
                d.insert(d.default_layer(), usize::MAX, Node::new(id, NodeKind::Image(Box::new(im))))?;
                ids.push(id);
            }
            Ok(ids)
        })
        .unwrap()
    }

    /// Linked Images gives each linked image's format, size in pixels, resolution at the size it is
    /// placed at and file, and Embedded Images each embedded image's format, size and the memory
    /// its pixels take; `imageObjects` gives the same facts with the bytes the document holds for an
    /// embedded image, the text report writes the same rows, and Selection Only lists the selected
    /// images alone.
    #[test]
    fn image_rows_give_format_resolution_and_memory() {
        let mut s = Session::new();
        let half = Affine::scale(0.5);
        let ids = images_in(
            &mut s,
            &[
                ("a", "image/png", None, 1200, 800, half),
                ("b", "image/jpeg", None, 10, 10, half),
                ("c", "image/x-unheard-of", None, 3, 2, half),
                ("a", "image/png", Some("/art/photo.png"), 1200, 800, Affine::scale(0.48)),
                ("a", "image/png", Some("/art/photo.png"), 1200, 800, Affine::scale(0.24)),
                ("a", "image/png", Some("/art/wide.png"), 1200, 800, Affine::scale_non_uniform(0.5, 1.0)),
                ("a", "image/png", Some("/art/scan.tif"), 1200, 800, half),
                ("a", "image/png", Some("/art/flat.png"), 1200, 800, Affine::scale_non_uniform(0.5, 0.0)),
                // Both pixel axes on one line: neither has length 0, but the image has no area.
                ("a", "image/png", Some("/art/line.png"), 1200, 800, Affine::new([0.5, 0.5, 1.0, 1.0, 0.0, 0.0])),
                ("c", "image/x-unheard-of", Some("/art/odd.qqq"), 3, 2, half),
            ],
        );
        let i = s.execute("document.info", &json!({})).unwrap();
        let rows = |i: &Value, id: &str| -> Vec<(String, String)> {
            let section = i["sections"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
            section["rows"].as_array().unwrap().iter().map(|r| (r[0].as_str().unwrap().into(), r[1].as_str().unwrap().into())).collect()
        };
        let embedded = rows(&i, "embeddedImages");
        let values: Vec<&str> = embedded.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(
            values,
            [
                "PNG; 1200 × 800 px; estimated memory 3.7 MiB",
                "JPEG; 10 × 10 px; estimated memory 400 B",
                "Unknown format; 3 × 2 px; estimated memory 24 B"
            ]
        );
        let linked = rows(&i, "linkedImages");
        assert_eq!(
            linked,
            [
                ("photo.png", "PNG; 1200 × 800 px; 150 ppi — /art/photo.png"),
                ("photo.png", "PNG; 1200 × 800 px; 300 ppi — /art/photo.png"),
                ("wide.png", "PNG; 1200 × 800 px; 144 × 72 ppi — /art/wide.png"),
                ("scan.tif", "TIFF; 1200 × 800 px; 144 ppi — /art/scan.tif"),
                ("flat.png", "PNG; 1200 × 800 px; resolution unavailable — /art/flat.png"),
                ("line.png", "PNG; 1200 × 800 px; resolution unavailable — /art/line.png"),
                ("odd.qqq", "Unknown format; 3 × 2 px; 144 ppi — /art/odd.qqq"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        let objects = i["imageObjects"].as_array().unwrap();
        assert_eq!(objects.len(), 10);
        assert_eq!(
            (objects[0]["format"].clone(), objects[0]["effectivePpi"].clone(), objects[0]["memoryBytes"].clone(), objects[0]["storedBytes"].clone()),
            (json!("PNG"), json!([144.0, 144.0]), json!(1200 * 800 * 4), json!(100))
        );
        assert_eq!((objects[1]["format"].clone(), objects[1]["storedBytes"].clone()), (json!("JPEG"), json!(101)));
        assert_eq!(objects[2]["format"], Value::Null);
        // A linked image gives no memory and no stored bytes: the document holds only its preview.
        assert_eq!((objects[3]["memoryBytes"].clone(), objects[3]["storedBytes"].clone()), (Value::Null, Value::Null));
        let ppi = |o: &Value| -> Vec<f64> { o["effectivePpi"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect() };
        assert_eq!(ppi(&objects[3]).len(), 2, "{}", objects[3]);
        assert!(ppi(&objects[3]).iter().all(|v| (v - 150.0).abs() < 1e-9), "{}", objects[3]);
        assert_eq!(ppi(&objects[5]), [144.0, 72.0]);
        assert_eq!((objects[7]["effectivePpi"].clone(), objects[8]["effectivePpi"].clone()), (Value::Null, Value::Null));
        let text = s.execute("document.info", &json!({"format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nphoto.png: PNG; 1200 × 800 px; 150 ppi — /art/photo.png\n"), "{text}");
        assert!(text.contains(": JPEG; 10 × 10 px; estimated memory 400 B\n"), "{text}");
        // Selection Only lists the selected images alone, with the same rows.
        s.execute("select.set", &json!({"ids": [ids[1].0, ids[5].0]})).unwrap();
        let selected = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert_eq!(rows(&selected, "embeddedImages").iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), [values[1]]);
        assert_eq!(rows(&selected, "linkedImages"), [linked[2].clone()]);
    }

    /// An image placed at a very small size still has an area, so its row gives a resolution.
    #[test]
    fn a_tiny_placement_still_gives_a_resolution() {
        let mut s = Session::new();
        images_in(&mut s, &[("a", "image/png", Some("/art/huge.png"), 100_000, 100_000, Affine::scale(1e-7))]);
        let i = s.execute("document.info", &json!({})).unwrap();
        let ppi = i["imageObjects"][0]["effectivePpi"].as_array().map(|v| v.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect::<Vec<_>>());
        let ppi = ppi.unwrap_or_default();
        assert!(ppi.len() == 2 && ppi.iter().all(|v| (v / 7.2e8 - 1.0).abs() < 1e-9), "{}", i["imageObjects"][0]);
    }

    /// An image with no pixels across or down has no area, so its row gives no resolution whatever
    /// its transform.
    #[test]
    fn a_zero_pixel_image_has_no_resolution() {
        let mut s = Session::new();
        let half = Affine::scale(0.5);
        images_in(&mut s, &[("a", "image/png", Some("/art/none.png"), 0, 800, half), ("a", "image/png", Some("/art/flat.png"), 1200, 0, half)]);
        let i = s.execute("document.info", &json!({})).unwrap();
        let objects = i["imageObjects"].as_array().cloned().unwrap_or_default();
        assert_eq!(objects.iter().map(|o| o["effectivePpi"].clone()).collect::<Vec<_>>(), [Value::Null, Value::Null], "{objects:?}");
        let text = s.execute("document.info", &json!({"format": "text"})).unwrap()["text"].as_str().unwrap_or_default().to_string();
        assert!(text.contains("none.png: PNG; 0 × 800 px; resolution unavailable — /art/none.png\n"), "{text}");
        assert!(text.contains("flat.png: PNG; 1200 × 0 px; resolution unavailable — /art/flat.png\n"), "{text}");
    }

    /// A number of bytes reads in B below 1 KiB, else in KiB, MiB or GiB to a tenth, and a
    /// resolution to a tenth without a trailing `.0`.
    #[test]
    fn byte_sizes_and_resolutions_read_to_a_tenth() {
        let shown = [0, 1023, 1024, 1536, 1024 * 1024 - 1, 3_840_000, 5 << 30, u64::MAX].map(byte_size);
        assert_eq!(shown, ["0 B", "1023 B", "1 KiB", "1.5 KiB", "1 MiB", "3.7 MiB", "5 GiB", "17179869184 GiB"]);
        assert_eq!([150.0, 72.0 / 0.48, 205.714, 0.04, 0.001].map(ppi_number), ["150", "150", "205.7", "0.04", "0"]);
    }

    /// A `gradientObjects` entry's `kinds` gives the kind of each gradient listed by its kind
    /// rather than by a swatch, and null for a swatch's name, even one that reads like a kind and
    /// one an object's gradient of that kind shares; a type object's characters count as its own.
    #[test]
    fn gradient_kinds_tell_kinds_from_swatch_names() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let ramp = |kind: &str| json!({"kind": kind, "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("swatch.new", &json!({"name": "Radial gradient", "gradient": ramp("linear")})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [r], "swatch": "Radial gradient"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [r], "gradient": ramp("conic")})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "gradient": ramp("diamond")})).unwrap();
        // The swatch's name and a radial gradient's kind name are listed once, as the name.
        let both = s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [both], "swatch": "Radial gradient"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [both], "gradient": ramp("radial")})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        let entry = |id: &Value| i["gradientObjects"].as_array().unwrap().iter().find(|e| e["id"] == *id).unwrap().clone();
        assert_eq!(
            (entry(&r)["gradients"].clone(), entry(&r)["kinds"].clone()),
            (json!(["Radial gradient", "Conic gradient"]), json!([null, "conic"]))
        );
        assert_eq!((entry(&t)["gradients"].clone(), entry(&t)["kinds"].clone()), (json!(["Diamond gradient"]), json!(["diamond"])));
        assert_eq!((entry(&both)["gradients"].clone(), entry(&both)["kinds"].clone()), (json!(["Radial gradient"]), json!([null])));
    }

    #[test]
    fn pixel_perfect_snaps_edges_and_strokes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
        s.execute("stroke.set", &json!({"weight": 0.8})).unwrap();
        s.execute("object.makePixelPerfect", &json!({})).unwrap();
        let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
        let b = n.geometric_bounds().unwrap();
        // 1 pt (odd) stroke → edges on half pixels, whole-pixel size.
        assert_eq!((b.x0, b.y0, b.width(), b.height()), (10.5, 20.5, 30.0, 10.0));
        assert_eq!(n.appearance.stroke_width(), 1.0);
        s.execute("stroke.set", &json!({"weight": 2})).unwrap();
        s.execute("object.makePixelPerfect", &json!({})).unwrap();
        let b = s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
        assert_eq!((b.x0.fract(), b.y0.fract()), (0.0, 0.0));
    }
}
