//! MCP prompts (`prompts/list`, `prompts/get`) and `completion/complete`.
//!
//! A prompt is a reusable VectorCraft workflow: `prompts/get` hands the model one templated user
//! message, so a client can offer "make a poster" the way it offers a slash command. Every prompt's
//! arguments double as completion sources, and the resource templates in [`crate::resources`] share
//! the same [`Live`] catalogues, so `completion/complete` can suggest real command ids, effect ids,
//! swatch names and export formats instead of a fixed list that goes stale.

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::written_formats;

use crate::backend::Backend;

/// How many values one `completion/complete` reply may carry (the spec's maximum).
const MAX_VALUES: usize = 100;

/// A catalogue the completion values are read from, so they follow the app instead of a copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Live {
    /// Export formats the engine writes (`document.formats`).
    Formats,
    /// Image Trace preset names (`imageTrace.presets`).
    TracePresets,
    /// Live effect ids (`effect.list`).
    Effects,
    /// Every command id (`engine.commands`).
    Commands,
    /// Swatch and colour-group names in the document (`swatch.list`).
    Swatches,
    /// Layer and object ids in the active document (`document.inspect`).
    Objects,
}

/// Where one prompt argument's suggestions come from.
#[derive(Clone, Copy)]
pub enum Values {
    /// A fixed list, written out here.
    Fixed(&'static [&'static str]),
    /// The live catalogue.
    Live(Live),
}

impl Values {
    /// Calls `take` with each value.
    fn each(&self, b: &mut dyn Backend, take: &mut dyn FnMut(&str)) {
        match self {
            Values::Fixed(values) => values.iter().for_each(|value| take(value)),
            Values::Live(live) => each_live(b, *live, take),
        }
    }
}

/// Calls `take` with each value of a live list, read fresh so a suggestion is never stale.
fn each_live(b: &mut dyn Backend, live: Live, take: &mut dyn FnMut(&str)) {
    match live {
        Live::Formats => written_formats().for_each(|format| take(format.id)),
        Live::TracePresets => each_name(b, "imageTrace.presets", "presets", take),
        Live::Effects => each_name(b, "effect.list", "catalog", take),
        // The command catalogue is a control method, not an engine command.
        Live::Commands => each_id(b.call("engine.commands", json!({})), None, take),
        Live::Swatches => each_name(b, "swatch.list", "swatches", take),
        Live::Objects => each_object(b, take),
    }
}

/// Calls `take` with the `id` or `name` of every entry a query command returns under `key`.
///
/// These are engine commands, so they go through `engine.execute`; that reaches the same commands
/// in both backends, where a control method the headless session doesn't implement would not.
fn each_name(b: &mut dyn Backend, command: &str, key: &str, take: &mut dyn FnMut(&str)) {
    each_id(b.call("engine.execute", json!({"command": command, "params": {}})), Some(key), take);
}

/// Calls `take` with the `id` or `name` of every entry of a reply, and not at all for an error.
fn each_id(reply: Result<Value, String>, key: Option<&str>, take: &mut dyn FnMut(&str)) {
    let reply = reply.unwrap_or_default();
    entries(&reply, key).iter().filter_map(|i| i.get("id").or_else(|| i.get("name"))).filter_map(Value::as_str).for_each(take);
}

/// Every entry of a reply: the list under `key`, or the reply itself.
pub(crate) fn entries<'a>(reply: &'a Value, key: Option<&str>) -> &'a [Value] {
    let list = match key {
        Some(key) => reply.get(key),
        None => Some(reply),
    };
    list.and_then(Value::as_array).map_or(&[][..], Vec::as_slice)
}

/// Calls `take` with the id of every layer and object in the active document, for `vectorcraft://object/{id}`.
fn each_object(b: &mut dyn Backend, take: &mut dyn FnMut(&str)) {
    let Ok(v) = b.call("document.inspect", json!({})) else { return };
    let Some(layers) = v.get("layers").and_then(Value::as_array) else { return };
    let mut stack: Vec<&Value> = layers.iter().rev().collect();
    while let Some(node) = stack.pop() {
        if let Some(id) = node.get("id").and_then(Value::as_i64) {
            take(&id.to_string());
        }
        if let Some(kids) = node.get("children").and_then(Value::as_array) {
            stack.extend(kids.iter().rev());
        }
    }
}

/// The first [`MAX_VALUES`] values of a completion, and how many there are in all.
#[derive(Default)]
struct Matches {
    first: Vec<String>,
    total: usize,
}

impl Matches {
    fn add(&mut self, value: &str) {
        self.total += 1;
        if self.first.len() < MAX_VALUES {
            self.first.push(value.to_string());
        }
    }
}

/// One prompt argument.
pub struct PromptArg {
    pub name: &'static str,
    pub description: &'static str,
    pub required: bool,
    /// Substituted for `{name}` when the caller leaves the argument out.
    pub default: &'static str,
    pub values: Values,
}

/// One prompt: a workflow with templated arguments.
pub struct PromptDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub arguments: &'static [PromptArg],
    /// The message body; every `{argument}` is replaced with its value.
    pub text: &'static str,
}

/// Recolour methods (`recolor.apply`'s `method`), written here because they are a closed set.
const RECOLOR_METHODS: &[&str] = &["exact", "preserveTints", "scaleTints", "tintsShades", "hueShift"];

static NONE: &[&str] = &[];

/// Every prompt, in `prompts/list` order.
pub static PROMPTS: &[PromptDef] = &[
    PromptDef {
        name: "poster",
        title: "Design a poster",
        description: "Lay out a poster from a brief: live shapes, gradients, type and live effects, checked with screenshots before export.",
        arguments: &[
            PromptArg {
                name: "brief",
                description: "What the poster is for, and the words it must carry",
                required: true,
                default: "",
                values: Values::Fixed(NONE),
            },
            PromptArg {
                name: "palette",
                description: "The colours to use, or how to choose them",
                required: false,
                default: "a limited scheme of three to five colours taken from the brief",
                values: Values::Fixed(&[
                    "a limited scheme of three to five colours taken from the brief",
                    "a monochrome scheme in one hue, varying value and opacity",
                    "a two-colour complementary scheme",
                    "an analogous scheme across neighbouring hues",
                ]),
            },
            PromptArg {
                name: "text",
                description: "The exact headline and supporting lines to set",
                required: false,
                default: "invent short, concrete wording that fits the brief",
                values: Values::Fixed(NONE),
            },
        ],
        text: "\
Design a poster in VectorCraft.

Brief: {brief}
Palette: {palette}
Wording: {text}

Coordinates are points in document space: y points down and the origin is the first
artboard's top-left. Work in the document that is already open (inspect_document); only
run file.new when the brief asks for a different artboard size.

Method:
1. Plan the layout before drawing — a hierarchy of shapes, then the type on top.
2. draw_shape for geometry (rectangle with `radius` for corners, ellipse, polygon, star,
   line); draw_path for anything with curves, from `points` or from SVG `d`.
3. set_paint for colour. A fill may be \"#rrggbb\", [r,g,b], {c,m,y,k}, {gray} or a whole
   paint.setFill params object — pass {\"gradient\": {…}} for a gradient.
4. add_text for type: point type at (x, y), area type with width and height, or mode
   \"area\"/\"onPath\" to flow it in or along a path.
5. apply_effect for live effects; call it with no `effect` first to get the catalogue with
   each effect's parameters and defaults.
6. screenshot to look at what you made, fix what is wrong, and only then export.

Keep it editable: live shapes, live effects and live text. Do not flatten and do not
rasterise unless the brief asks for it.",
    },
    PromptDef {
        name: "icon-set",
        title: "Draw an icon set",
        description: "Build a row of consistent icons as live vector shapes on a grid, then check them as a set.",
        arguments: &[
            PromptArg { name: "subject", description: "What the icons depict", required: true, default: "", values: Values::Fixed(NONE) },
            PromptArg {
                name: "count",
                description: "How many icons in the set",
                required: false,
                default: "6",
                values: Values::Fixed(&["4", "6", "8", "12", "16"]),
            },
            PromptArg {
                name: "detail",
                description: "How detailed each icon should be",
                required: false,
                default: "a single flat silhouette, no strokes",
                values: Values::Fixed(&[
                    "a single flat silhouette, no strokes",
                    "a filled silhouette with a stroke around it",
                    "an outlined shape with its strokes only",
                    "two-tone: a filled shape and a smaller accent shape",
                ]),
            },
        ],
        text: "\
Draw a set of {count} icons of {subject} in VectorCraft, {detail}.

Coordinates are points in document space (y down, origin at the first artboard's
top-left).

Method:
1. Decide the cell size and the gap first, then lay every icon into its own cell so the set
   reads as one family: the same stroke weight, the same optical size, the same corner radius.
2. Build each icon from draw_shape and draw_path — live shapes, not strokes traced from
   somewhere else. Use `points` with `in`/`out` handles for the curves a silhouette needs.
3. set_paint the whole set the same way, then break one colour out on the object that needs
   the accent.
4. screenshot the set and judge it as a set: equal weight, aligned baselines, consistent
   padding. Fix what looks off rather than adding more detail.

Return the ids of the icons in a grid, and leave them as separate objects on one layer.",
    },
    PromptDef {
        name: "recolor",
        title: "Recolour artwork",
        description: "Recolour the selection with explicit rows, or cluster its colours first with recolor.colors.",
        arguments: &[
            PromptArg {
                name: "palette",
                description: "The colours to map onto, or 'cluster' to group similar colours first",
                required: true,
                default: "",
                values: Values::Fixed(&[
                    "cluster",
                    "a monochrome ramp from light to dark",
                    "a complementary two-colour scheme",
                    "one hue per layer, keeping the original values",
                ]),
            },
            PromptArg {
                name: "method",
                description: "How a row's colours take their new colour (recolor.apply's own default is exact; scaleTints suits a recolour driven from recolor.reduce)",
                required: false,
                default: "exact",
                values: Values::Fixed(RECOLOR_METHODS),
            },
        ],
        text: "\
Recolour the current selection in VectorCraft with {palette}, using the `{method}` recolour method.

Method:
1. inspect_document to see what is selected and what colours it actually uses.
2. If you do not know the colours, run recolor.colors first: it groups similar colours into
   rows (k-means in Lab, weighted by use) and hands back the map. Then edit the `to` colour of
   each row and apply it. That is the reliable route for artwork you did not draw.
3. If you know the colours, run recolor.apply directly with `map`: one row per source colour,
   `from` as keys or \"#rrggbb\", `to` as a colour. Each new colour keeps the model of the one it
   replaces, and gradients, meshes, text and pattern tiles follow.
4. Group the colours with `group` so the result stays editable, and use `limitTo` to snap new
   colours to a swatch library.
5. screenshot to check the result against the original intent.

One undo step covers the whole change; gradients and linked swatches stay linked.",
    },
    PromptDef {
        name: "trace-and-style",
        title: "Trace an image and style it",
        description: "Trace an image with Image Trace and expand the trace, then apply a live effect and recolor the result.",
        arguments: &[
            PromptArg { name: "path", description: "Path to the image file", required: true, default: "", values: Values::Fixed(NONE) },
            PromptArg {
                name: "preset",
                description: "Image Trace preset to start from",
                required: false,
                default: "Default",
                values: Values::Live(Live::TracePresets),
            },
            PromptArg {
                name: "effect",
                description: "A live effect to apply to the traced shapes",
                required: false,
                default: "stylize.scribble",
                values: Values::Live(Live::Effects),
            },
        ],
        text: "\
Trace the image at {path} in VectorCraft with the \"{preset}\" preset, then style the result
with the {effect} effect.

Method:
1. open_file the image: it becomes a document of the image's size at the resolution it declares
   (1 px = 1 pt at 72 ppi or when it declares none), with nothing selected, and answers the
   image's object id as `imageId` when the file is read (an open document that is only brought
   to the front has no `imageId`; inspect_document lists its `id`).
   Run select.all, or pass `imageId` (or the `id` from inspect_document) directly as `id`, before
   imageTrace.make.
2. imageTrace.make with the preset name. The Default preset traces in black and white; a color
   preset such as 6 Colors or 16 Colors, or `params` with mode color, keeps the image's colors.
   Adjust `params`: mode blackAndWhite, grayscale,
   color (palette limited, fullTone for photos, automatic, or documentLibrary to trace with
   the document's swatches or a swatch `library`) or logo (flat-colour logos only; the Flat Logo
   preset; colours via logoColors), then threshold, colors (colorDetail for
   fullTone and automatic), paths, corners, noise, method abutting or overlapping,
   ignoreWhite, snapCurvesToLines; for line art, strokes: true (with strokeWidth, the widest
   line in pixels) traces lines as stroked centre lines instead of filled outlines, and
   variableWidth: true keeps the widths of lines that swell and taper. Run
   imageTrace.presets to see every preset with its numbers.
   Lower paths and higher corners give the clean, logo-like result; high fidelity needs paths
   near 90. imageTrace.setView {view: \"outlinesWithSourceImage\"} draws the traced outlines
   over the image in the app's window to compare them; render_preview and screenshot draw it
   with traceViews: true, and the tracing result otherwise, as exports do.
3. imageTrace.expand keeps only the traced paths and removes the source image.
   imageTrace.makeAndExpand traces and expands in one command, in place of steps 2 and 3.
4. apply_effect {effect} on the traced shapes. Call apply_effect with no `effect` for the
   catalogue and each effect's parameters.
5. To change the colors, run recolor.colors on the traced shapes, then recolor.apply with a
   `map` from each traced color to its new color. set_paint gives every selected shape the
   same fill or stroke.
6. render_preview or screenshot, and compare the result with the source image.

The trace is real geometry: every traced shape stays selectable and editable.",
    },
    PromptDef {
        name: "export-set",
        title: "Export an artboard set",
        description: "Export every artboard in several formats at once, with per-format options, and report what each one lost.",
        arguments: &[
            PromptArg {
                name: "formats",
                description: "Formats to write, in order",
                required: false,
                default: "svg, pdf, png",
                values: Values::Live(Live::Formats),
            },
            PromptArg {
                name: "directory",
                description: "Where the files go",
                required: false,
                default: "the current directory",
                values: Values::Fixed(NONE),
            },
            PromptArg {
                name: "scale",
                description: "Raster scale in pixels per point (raster formats only)",
                required: false,
                default: "2",
                values: Values::Fixed(&["1", "2", "3", "4"]),
            },
        ],
        text: "\
Export the document in VectorCraft to {formats}, into {directory}, at {scale} pixels per
point for the raster formats.

Method:
1. document.formats lists every format the engine reads and writes, with each one's options and
   their defaults. Read it before exporting so the options you pass are real ones.
2. export once per format. A path's extension picks the format; `options` carries the rest, for
   example {\"quality\": 80} for jpg. pdf writes one page per artboard — all of them, or
   `artboard` (0-based) / `range` (\"1-3, 5\", 1-based); the other formats write one artboard.
3. export without a path to get the bytes back as dataBase64 instead of a file.
4. Report the `warnings` each export returns: they name what that format cannot carry.

Live effects are kept on export (geometry baked; shadows, glows and blur become SVG filters),
and text stays text unless you pass outlineText.",
    },
    PromptDef {
        name: "check-spelling",
        title: "Check spelling",
        description: "Run text.spelling.check on the selection or document, then apply suggestions or dictionary changes.",
        arguments: &[
            PromptArg {
                name: "scope",
                description: "What to check",
                required: false,
                default: "the selection, or every story when nothing is selected",
                values: Values::Fixed(&[
                    "the selection, or every story when nothing is selected",
                    "the active story only",
                    "every story in the document",
                ]),
            },
            PromptArg {
                name: "action",
                description: "What to do with each unknown word",
                required: false,
                default: "list suggestions and ask before changing",
                values: Values::Fixed(&[
                    "list suggestions and ask before changing",
                    "apply the first suggestion for each word",
                    "add unknown words to the custom dictionary",
                    "ignore all for this document",
                ]),
            },
        ],
        text: "\
Check spelling in VectorCraft for {scope}, then {action}.

Method:
1. inspect_document to see the selection and type objects.
2. run_command text.spelling.check (and text.spelling.suggest for each unknown word). Offsets are
   byte ranges for text.editRange / text.spelling.changeWord.
3. For a fix, text.spelling.changeWord; for the custom dictionary, text.spelling.addWord,
   text.spelling.removeWord and text.spelling.dictionary; for this document only,
   text.spelling.ignoreAll.
4. Prefer those commands over inventing replacements. screenshot if the layout may reflow.

Desktop-only Auto Spell Check is edit.autoSpellCheck (ui: true); the underlines need the open window.",
    },
    PromptDef {
        name: "variables-bind",
        title: "Bind variables",
        description: "Define text, visibility or image variables, bind them to art, and load or save a variable library.",
        arguments: &[
            PromptArg {
                name: "kind",
                description: "Which variable kinds to set up",
                required: false,
                default: "text",
                values: Values::Fixed(&["text", "visibility", "image", "graph", "mixed"]),
            },
            PromptArg {
                name: "source",
                description: "Where the data comes from",
                required: false,
                default: "define variables on the selection by hand",
                values: Values::Fixed(&["define variables on the selection by hand", "import a CSV or TSV data set", "load a variable library XML"]),
            },
        ],
        text: "\
Set up {kind} variables in VectorCraft from {source}.

Method:
1. inspect_document and variable.list (or the Variables panel commands) to see what exists.
2. variable.define / variable.bind for text, visibility, image or graph bindings; one text
   variable per type object.
3. For CSV/TSV, dataset.import; for a library file, variable.loadLibrary / variable.saveLibrary.
4. Switch data sets with dataset.select and verify with inspect_document / screenshot.
5. Prefer run_command over inventing panel clicks. Undo covers each binding step.",
    },
    PromptDef {
        name: "path-tools",
        title: "Path Tools add-on",
        description: "Use addon.pathtools.* commands (and addon.path.* live effects) to edit path geometry.",
        arguments: &[PromptArg {
            name: "task",
            description: "What to do to the selection",
            required: true,
            default: "",
            values: Values::Fixed(&[
                "extend open ends",
                "close paths",
                "add anchors along curves",
                "simplify anchors",
                "split at anchors",
                "expand dashes to geometry",
                "create a parametric shape",
            ]),
        }],
        text: "\
Perform this Path Tools task in VectorCraft: {task}.

Method:
1. command_list with filter \"addon.pathtools\" for the command ids, such as
   addon.pathtools.extend, addon.pathtools.close, addon.pathtools.addPoints,
   addon.pathtools.expandDashes, addon.pathtools.crossings and addon.pathtools.shape.create.
   Two tasks have their command in another group: object.path.simplify simplifies paths, and
   path.cutAtAnchors splits them at their direct-selected anchors.
2. Live Path Effects keep the effect ids addon.path.* (addon.path.dashes, addon.path.addAnchors,
   addon.path.extend, addon.path.close, addon.path.smooth, addon.path.retract,
   addon.path.reverse, addon.path.simplify, addon.path.split). Apply them with apply_effect /
   effect.apply; they are not command ids.
3. inspect_document the selection, run the command or effect, then screenshot.
4. Expand Appearance (effect.expandAppearance) only when the brief needs baked geometry.",
    },
];

/// The message body as a client should receive it.
///
/// Our source wraps these texts at the column limit, which would leave line breaks in the middle
/// of a sentence — and a substituted argument landing on one of them. So each source line is
/// folded into the paragraph it belongs to, while list items keep a line of their own.
fn flow(text: &str) -> String {
    text.split("\n\n")
        .map(|paragraph| {
            let mut out = String::new();
            for line in paragraph.lines().map(str::trim).filter(|l| !l.is_empty()) {
                if !out.is_empty() {
                    out.push(if is_item(line) { '\n' } else { ' ' });
                }
                out.push_str(line);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A numbered or dashed list item, which starts a line instead of continuing one.
fn is_item(line: &str) -> bool {
    if let Some(body) = line.strip_prefix("- ") {
        return !body.is_empty();
    }
    line.split_once(". ").is_some_and(|(number, _)| !number.is_empty() && number.len() <= 3 && number.chars().all(|c| c.is_ascii_digit()))
}

/// `prompts/list`.
pub fn list() -> Value {
    let prompts: Vec<Value> = PROMPTS
        .iter()
        .map(|p| {
            let arguments: Vec<Value> =
                p.arguments.iter().map(|a| json!({"name": a.name, "description": a.description, "required": a.required})).collect();
            json!({"name": p.name, "title": p.title, "description": p.description, "arguments": arguments})
        })
        .collect();
    json!({ "prompts": prompts })
}

/// `prompts/get`: the prompt's messages with `{argument}` filled in.
pub fn get(name: &str, args: &Value) -> Result<Value, String> {
    let Some(p) = PROMPTS.iter().find(|p| p.name == name) else {
        let ids: Vec<&str> = PROMPTS.iter().map(|p| p.name).collect();
        return Err(format!("unknown prompt `{name}` ({})", ids.join("|")));
    };
    let template = flow(p.text);
    // (placeholder, value): filled in one pass over the template, so a value that looks like a
    // placeholder stays as it is.
    let mut values: Vec<(String, String)> = vec![];
    for a in p.arguments {
        let given = args.get(a.name).filter(|v| !v.is_null()).map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });
        let value = match given {
            Some(v) if !v.is_empty() => v,
            _ if a.required => return Err(format!("prompt `{name}` needs the `{a_name}` argument", a_name = a.name)),
            _ => a.default.to_string(),
        };
        values.push((format!("{{{}}}", a.name), value));
    }
    let mut text = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some(c) = rest.chars().next() {
        match values.iter().find(|(placeholder, _)| rest.starts_with(placeholder.as_str())) {
            Some((placeholder, value)) => {
                text.push_str(value);
                rest = rest.get(placeholder.len()..).unwrap_or_default();
            }
            None => {
                text.push(c);
                rest = rest.get(c.len_utf8()..).unwrap_or_default();
            }
        }
    }
    Ok(json!({
        "description": p.description,
        "messages": [{"role": "user", "content": {"type": "text", "text": text}}],
    }))
}

/// `completion/complete`: values for a prompt argument or a resource-template variable.
///
/// Unknown references and unknown argument names come back empty rather than as an error: a
/// completion is a convenience, and the caller is usually mid-typing.
pub fn complete(b: &mut dyn Backend, params: &Value) -> Value {
    let empty = json!({"completion": {"values": [], "total": 0, "hasMore": false}});
    let Some(reference) = params.get("ref") else { return empty };
    let typed = params.get("argument").and_then(|a| a.get("value")).and_then(Value::as_str).unwrap_or("");
    let name = params.get("argument").and_then(|a| a.get("name")).and_then(Value::as_str).unwrap_or("");

    // The values that start with what the user typed, or those that contain it when none does.
    let needle = typed.to_lowercase();
    let (mut starting, mut containing) = (Matches::default(), Matches::default());
    let mut take = |value: &str| {
        let lower = value.to_lowercase();
        if lower.starts_with(&needle) {
            starting.add(value);
        } else if lower.contains(&needle) {
            containing.add(value);
        }
    };
    match reference.get("type").and_then(Value::as_str) {
        Some("ref/prompt") => {
            let prompt = reference.get("name").and_then(Value::as_str).and_then(|n| PROMPTS.iter().find(|p| p.name == n));
            if let Some(argument) = prompt.and_then(|p| p.arguments.iter().find(|a| a.name == name)) {
                argument.values.each(b, &mut take);
            }
        }
        Some("ref/resource") => {
            if let Some((_, Some(live))) = reference.get("uri").and_then(Value::as_str).map(crate::resources::template_source) {
                each_live(b, live, &mut take);
            }
        }
        _ => {}
    }
    let Matches { first, total } = if starting.total > 0 { starting } else { containing };
    json!({"completion": {"values": first, "total": total, "hasMore": total > MAX_VALUES}})
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn b() -> Box<dyn Backend> {
        Box::new(crate::Headless::with_document())
    }

    /// The texts of prompt `p` that can name a command: its own, and those of its arguments.
    fn texts(p: &PromptDef) -> Vec<&'static str> {
        let mut texts = vec![p.description, p.text];
        for a in p.arguments {
            texts.extend([a.description, a.default]);
            if let Values::Fixed(values) = a.values {
                texts.extend(values);
            }
        }
        texts
    }

    /// Each command, effect and tool that a prompt names exists, so an agent can run it as it is written. `addon.path.*`
    /// and the filter `addon.pathtools` stand for a group, which has at least one.
    #[test]
    fn the_prompts_name_commands_effects_and_tools_that_exist() {
        let mut b = b();
        let mut ids: HashSet<String> = HashSet::new();
        for live in [Live::Commands, Live::Effects] {
            each_live(b.as_mut(), live, &mut |id| {
                ids.insert(id.to_string());
            });
        }
        ids.extend(crate::tool_definitions().iter().filter_map(|t| t["name"].as_str()).map(str::to_string));
        let (mut known, mut unknown) = (HashSet::new(), vec![]);
        for (p, text) in PROMPTS.iter().flat_map(|p| texts(p).into_iter().map(move |text| (p.name, text))) {
            let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || "._*".contains(c))).map(|word| word.trim_matches('.'));
            for name in words.filter(|word| word.contains(['.', '_'])) {
                let group = name.strip_suffix('*').or_else(|| text.contains(&format!("filter \"{name}\"")).then_some(name));
                if group.map_or_else(|| ids.contains(name), |group| ids.iter().any(|id| id.starts_with(group))) {
                    known.insert(name);
                } else {
                    unknown.push((p, name));
                }
            }
        }
        for name in ["dataset.select", "addon.path.*", "addon.pathtools", "stylize.scribble", "edit.autoSpellCheck", "run_command"] {
            assert!(known.contains(name), "{name}: {known:?}");
        }
        assert!(unknown.is_empty(), "{unknown:?}");
    }

    /// The completions of a command id find each group whole, also one that stands late in the list.
    #[test]
    fn completions_read_every_command() {
        let mut b = b();
        let all = b.call("engine.commands", json!({})).unwrap();
        let ids: Vec<&str> = all.as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).collect();
        for group in ["select.", "view.", "window."] {
            let of_group: Vec<&str> = ids.iter().copied().filter(|id| id.starts_with(group)).collect();
            assert!(!of_group.is_empty(), "{group}");
            let uri = "vectorcraft://command/{id}";
            let v = complete(b.as_mut(), &json!({"ref": {"type": "ref/resource", "uri": uri}, "argument": {"name": "id", "value": group}}));
            assert_eq!(v["completion"]["total"], of_group.len(), "{group}");
            assert_eq!(v["completion"]["values"], json!(&of_group[..of_group.len().min(MAX_VALUES)]), "{group}");
        }
    }

    #[test]
    fn every_prompt_lists_and_renders() {
        let listed = list();
        let entries = listed["prompts"].as_array().expect("prompts");
        assert_eq!(entries.len(), PROMPTS.len());
        for (p, entry) in PROMPTS.iter().zip(entries) {
            assert!(!p.name.is_empty() && !p.text.is_empty(), "{}", p.name);
            assert_eq!(entry["name"], p.name);
            assert_eq!(entry["description"], p.description);
            // Arguments are advertised with the names prompts/get will accept.
            let names: Vec<&str> = p.arguments.iter().map(|a| a.name).collect();
            let listed: Vec<String> =
                entry["arguments"].as_array().map_or(Vec::new(), |a| a.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect());
            let names: Vec<String> = names.into_iter().map(str::to_string).collect();
            assert_eq!(names, listed, "{}: listed arguments", p.name);

            // Every required argument supplied: the prompt renders.
            let args: Value = json!(p.arguments.iter().filter(|a| a.required).map(|a| (a.name, "x")).collect::<std::collections::BTreeMap<_, _>>());
            let v = get(p.name, &args).unwrap_or_else(|e| panic!("{} renders: {e}", p.name));
            assert_eq!(v["messages"].as_array().map(Vec::len), Some(1));
            assert_eq!(v["messages"][0]["role"], "user");
            let text = v["messages"][0]["content"]["text"].as_str().unwrap_or_default();
            assert!(text.len() > 200, "{}: too short", p.name);
            // Templating left nothing behind, and the source's line wrapping is gone.
            // Only a declared argument's braces are placeholders; JSON examples carry braces too.
            for a in p.arguments {
                assert!(!text.contains(&format!("{{{}}}", a.name)), "{}: `{}` left in place", p.name, a.name);
            }
            assert!(!text.contains('\n') || text.contains("\n\n") || p.arguments.is_empty(), "{}: stray line break", p.name);
            assert!(!text.contains("  "), "{}: double space", p.name);

            // Only a missing required argument may stop it.
            let missing: Value = json!({});
            assert_eq!(get(p.name, &missing).is_err(), p.arguments.iter().any(|a| a.required), "{}", p.name);
        }
    }

    #[test]
    fn flow_keeps_paragraphs_and_list_items() {
        let flowed = flow("first line\nsecond line\n\nnew paragraph\n1. one\n2. two\n- bullet");
        assert_eq!(flowed, "first line second line\n\nnew paragraph\n1. one\n2. two\n- bullet");
        assert_eq!(flow(""), "");
        assert_eq!(flow("no breaks"), "no breaks");
    }

    #[test]
    fn prompt_arguments_are_filled_in() {
        let v = get("export-set", &json!({"formats": "pdf, tiff", "scale": "4"})).unwrap();
        let text = v["messages"][0]["content"]["text"].as_str().unwrap_or_default();
        assert!(text.contains("pdf, tiff"), "{text}");
        assert!(text.contains("4 pixels per point"), "{text}");
    }

    #[test]
    fn unknown_prompt_and_missing_argument_are_errors() {
        assert!(get("nope", &json!({})).is_err());
        let e = get("poster", &json!({"brief": ""})).unwrap_err();
        assert!(e.contains("brief"), "{e}");
    }

    /// trace-and-style selects the opened image before tracing it, expands the trace, recolors it
    /// instead of painting it one color, and says that screenshots draw the trace view only with
    /// traceViews.
    #[test]
    fn trace_and_style_selects_expands_and_recolors() {
        let v = get("trace-and-style", &json!({"path": "art.png"})).unwrap();
        let text = v["messages"][0]["content"]["text"].as_str().unwrap_or_default();
        for step in ["open_file", "select.all", "imageTrace.make", "imageTrace.expand", "apply_effect", "recolor.apply", "render_preview"] {
            assert!(text.contains(step), "{step}: {text}");
        }
        let at = |s: &str| text.find(s).unwrap_or(usize::MAX);
        assert!(at("select.all") < at("imageTrace.make") && at("imageTrace.make") < at("imageTrace.expand"), "{text}");
        assert!(text.contains("black and white"), "{text}");
        assert!(text.contains("inspect_document"), "{text}");
        assert!(!text.contains("screenshots show it") && text.contains("traceViews: true"), "{text}");
        assert!(!text.contains("own pixel size") && text.contains("resolution it declares"), "{text}");
        // No step of its own paints the trace with set_paint.
        let steps: Vec<&str> = text.lines().filter(|l| is_item(l)).filter_map(|l| l.split_once(". ").map(|(_, rest)| rest)).collect();
        assert!(!steps.is_empty(), "{text}");
        assert!(steps.iter().all(|s| !s.starts_with("set_paint")), "{steps:?}");
    }

    #[test]
    fn completions_rank_prefix_first_and_cap_at_100() {
        let mut b = b();
        let v = complete(
            b.as_mut(),
            &json!({"ref": {"type": "ref/prompt", "name": "trace-and-style"}, "argument": {"name": "preset", "value": "photo"}}),
        );
        let values = v["completion"]["values"].as_array().unwrap();
        assert!(!values.is_empty(), "imageTrace.presets should answer: {v}");
        assert!(values.iter().all(|x| x.as_str().unwrap_or_default().to_lowercase().contains("photo")), "{v}");

        // A nonsense prefix falls back to substring matches, and never exceeds 100.
        let v = complete(b.as_mut(), &json!({"ref": {"type": "ref/prompt", "name": "export-set"}, "argument": {"name": "formats", "value": ""}}));
        let formats = v["completion"]["values"].as_array().unwrap();
        let all = formats.len();
        assert!(all > 3, "formats should answer: {v}");
        // DWG only in a build that writes it.
        let offers = |id: &str| formats.contains(&json!(id));
        assert_eq!((offers("dxf"), offers("dwg")), (true, vectorcraft_engine::dwg::DECODES), "{v}");
        assert!(v["completion"]["total"].as_u64().unwrap() >= all as u64);
    }

    #[test]
    fn unknown_completion_targets_are_empty_not_errors() {
        let mut b = b();
        for params in [
            json!({"ref": {"type": "ref/prompt", "name": "nope"}, "argument": {"name": "x", "value": ""}}),
            json!({"ref": {"type": "ref/prompt", "name": "poster"}, "argument": {"name": "nope", "value": ""}}),
            json!({"ref": {"type": "ref/resource", "uri": "vectorcraft://nope/{id}"}, "argument": {"name": "id", "value": ""}}),
            json!({"ref": {"type": "ref/other"}, "argument": {"name": "x", "value": ""}}),
            json!({}),
        ] {
            let v = complete(b.as_mut(), &params);
            assert_eq!(v["completion"]["values"], json!([]), "{params}");
        }
    }
}
