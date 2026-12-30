//! The Swatches panel: new, delete and duplicate swatches, colour groups and sorting.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use serde_json::{Value, json};
use vectorcraft_color::swatch::InkColor;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientMethod, GradientStop, Paint, Swatch, SwatchGroup, tint_percent};
use vectorcraft_doc::inks::MixedStops;
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::swatches::{LinkFn, PaintFn, color_name, map_node_paints, node_colors, visit_node_paints};
use vectorcraft_doc::{Document, ImageBlob, NodeId, Selection};

use super::graph::{RestoredMasks, follow_wedge_shades, recolor_with_wedge_labels, wedge_shades};
use super::library::{SwatchTarget, add_swatches};
use super::paint::paint_from;
use super::{
    CommandSpec, Result, Session, bad, bool_or, check_numbers, check_switches, cmd, color_value, has_doc, ok, recorded_index, switch_or, text_param,
};
use crate::EngineError;
use crate::session::EditValidation;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "swatch.new",
            "New Swatch",
            ["Window", "Swatches"],
            None,
            "{name?, color? | colors?: [colour | {swatch, tint?}] (one swatch each, in one undo step; #rrggbbaa and #rgba are refused; `{swatch, tint}` is the paint paint.setFill gives, so a tint of a global or spot color becomes a tint swatch) | swatch? | gradient? | pattern?: name (default: the current fill, an error when it is None), tint?: 0..100 (% of the global or spot `swatch`, or of the one the current fill links to), mode?: \"gray\"|\"rgb\"|\"hsb\"|\"lab\"|\"cmyk\"|\"web\" (convert the colour; lab: CIE L*a*b*, how spot colours are usually defined), global?, spot? (a spot colour, always global), group?: colour group name (solid colours only; default: ungrouped), none?: true (the None paint), paint?: {color | swatch, tint? | gradient} as paint.setFill takes them or {pattern: name} (instead of color, colors, swatch, tint, gradient, pattern and none: giving both is an error, as is a `paint` that gives none of them), keepModel?: bool (as paint.setFill; `paint` may hold its own, which goes before this one), addToLibrary?: true (the current library, a new \"My Library\" when there is none) | id or name of a library (an unknown one is an error), newLibrary?: name of a library to make and make current (blank: \"My Library\"; instead of addToLibrary: asking for a library with both is an error); false for addToLibrary and null for either ask for none} save a colour, gradient or pattern as a swatch. addToLibrary and newLibrary also add each new swatch to that library under the swatch's name, numbered when another item of its kind there has it: a spot swatch, and a tint of one, as a spot color with its ink name, any other tint as the color it shows, a gradient without its placement, freeform points or swatch links, a pattern with the resources its art uses. An item with the same contents is not added again and keeps its name. The library is saved first, so when that fails the command is an error and makes no swatch; the undo step holds the swatches only, and undoing it, or a command.batch that rolls back, leaves the library as it is. An action records and plays the swatches without the library. Scripts and plug-ins can't ask for a library. A tint of a global or spot colour (below 100%, without mode, global or spot) becomes a tint swatch, \"Name 40%\", linked to its base: it follows edits to the base and applies as that tint of it. A gradient swatch keeps the gradient's aspect (with or without start/end) and holds no link to the swatch its gradient came from, and a pattern swatch holds the pattern untransformed. Names are unique (\"Sky 2\"); a colour's default name is its values (\"C=10 M=20 Y=30 K=0\", \"R=255 G=128 B=0\", \"Gray K=40\", \"L=55 a=60 b=40\") → {name, names: [every new swatch], library?: {id, items: [{kind: \"color\"|\"gradient\"|\"pattern\", name: its name in the library, existing: true for one that was there}]} (with addToLibrary or newLibrary)}",
            has_doc,
            swatch_new
        ),
        cmd!(
            "swatch.delete",
            "Delete Swatch",
            ["Window", "Swatches"],
            None,
            "{name? | names?: [swatch or colour group names] (a group goes with its swatches), unlink?: true (art using a deleted global or gradient swatch keeps its colour or gradient, unlinked, and stays linked while the first swatch of the name stays; false keeps the stale link)} delete in one undo step → {deleted, unlinked: paints unlinked}",
            has_doc,
            swatch_delete
        ),
        cmd!(
            "swatch.newGroup",
            "New Color Group",
            ["Window", "Swatches"],
            None,
            "{name?, swatches?: [names] (solid colours move into the group; gradients, patterns and None stay), colors?: [colour | {swatch, tint?}] (added as new swatches; #rrggbbaa and #rgba are refused; `{swatch, tint}` below 100% of a global or spot color adds a tint swatch, \"Name 40%\", linked to it, and any other `{swatch}` its color), keepModel?: bool (as paint.setFill), fromArtwork?: false (add the unique colours of the selected art: fills, strokes, text, gradient stops and mesh points; a colour linked to a global swatch moves that swatch into the group), toGlobal?: true (with fromArtwork: the new swatches are global and the selected art's matching unlinked colours link to them), includeTints?: false (with fromArtwork: tints of global swatches also get swatches of their own)} → {name, swatches: [names in the group], linked: paints linked}",
            has_doc,
            swatch_new_group
        ),
        cmd!("swatch.duplicate", "Duplicate Swatch", ["Window", "Swatches"], None, "{name}", has_doc, swatch_duplicate),
        cmd!("swatch.sortByName", "Sort by Name", ["Window", "Swatches"], None, "{}", has_doc, swatch_sort),
        cmd!(
            "swatch.edit",
            "Swatch Options",
            ["Window", "Swatches"],
            None,
            "{name, newName?, color? (e.g. {l, a, b} for a Lab colour; #rrggbbaa and #rgba are refused), keepModel?: bool (as paint.setFill; the swatch's own color and a color given with mode keep their model; `paint` may hold its own, which goes before this one), mode?: \"gray\"|\"rgb\"|\"hsb\"|\"lab\"|\"cmyk\"|\"web\" (convert the colour), global?, spot? (spot colours are always global), paint?: paint.setFill params ({color}, {gradient} or {swatch}) or {pattern: name} replacing the swatch's colour (instead of `color`: `paint` next to color, colors, swatch, tint, gradient, pattern or none is an error, as in swatch.new); gradient or pattern with one of the same kind (stored as swatch.new stores it: a gradient keeps its aspect with or without start/end and holds no swatch link; a stop may give sourceStop, a zero-based index into the original ramp, to preserve the display color of an exact copied mixed-ink stop; a pattern is untransformed), anyKind?: bool (with `paint`, and without mode, global and spot: the paint may be of another kind than the swatch's. A gradient or pattern, which a swatch in a color group refuses, and `{swatch, tint?}` of another global or spot color, which makes a tint swatch linked to it also at 100%, replace the swatch's paint, and so does any paint given to a tint swatch; the swatch is then neither global nor spot, and art linked to it keeps its color or gradient, unlinked)} edit a swatch in any colour group, as one undo step (none when nothing changes). Fills, strokes, text, gradient stops and tint swatches linked to a global swatch take its new colour (at their own tint) and name; turning Global off unlinks them (they keep their colour). When a pie's wedge turns from light to dark or back, the legend labels in the pie's wedges take the contrast a redraw gives them (white on a dark wedge, black on a light one), unless they have a fill of their own; the same goes for swatch.merge, swatch.editGroup and swatch.spotOptions. Paints given a gradient swatch's gradient follow its new name and keep their gradient. A new name must be unused by other image plates and active links. Renaming an embedded image plate also requires a non-process name and pixels owned by the embedded image. Placing the source TIFF again uses its original plate names. A fold line role the swatch carries (addon.packaging.roles) stays with it under its new name, and moves to a new swatch name when Global is turned off. Colour, mode and spot apply to solid colours only; without `anyKind`, a tint swatch only takes a new name (edit its base) → {name, relinked: paints changed}",
            has_doc,
            swatch_edit
        ),
        cmd!(
            query "swatch.list",
            "Swatches",
            [],
            None,
            "{group?: name (only that colour group's swatches)} → {swatches: [{name, kind: \"none\"|\"color\"|\"gradient\"|\"pattern\", group, global, spot, color?, hex?, tintOf?: base swatch of a tint swatch, tint?: its %, gradient?, pattern?}] (the built-in [Registration] after None: it prints on every plate and can't be edited, moved or deleted), groups: [{name, swatches: [names]}]}",
            has_doc,
            swatch_list
        ),
        cmd!(
            "swatch.move",
            "Move Swatch",
            ["Window", "Swatches"],
            None,
            "{name? | names?: [swatch names, in order; or colour group names to reorder the groups], to?: index in the destination (they go before the swatch or group now there; default: the end), group?: destination colour group (default: the ungrouped swatches; groups hold solid colours only)} reorder swatches or move them into or out of colour groups, as one undo step → {moved}",
            has_doc,
            swatch_move
        ),
        cmd!(
            "swatch.addUsedColors",
            "Add Used Colors",
            ["Window", "Swatches"],
            None,
            "{selection?: false (only the selected art's colours; default: all the art's), global?: false (the new swatches are global and the matching unlinked colours in that art link to them)} add a swatch for each colour used (fills, strokes, text, gradient stops, mesh points) that no solid swatch has yet, as one undo step (none when there is no new color; the Swatches panel menu's Add Selected Colors sends selection and global; with Global Edit on, the other members keep their colors) → {added: [names], linked}",
            has_doc,
            swatch_add_used
        ),
        cmd!(
            query "swatch.unused",
            "Select All Unused",
            ["Window", "Swatches"],
            None,
            "{} → {names: [the swatches nothing uses, in panel order]}: a colour is used when a paint links to it or an unlinked paint, gradient stop or mesh point has its colour; a gradient when a gradient links to it or has its stops; a pattern when it fills or strokes anything (art, symbols, pattern tiles, graphic styles, the art of brushes that strokes use, and the hidden pieces of a Shaper group count); a swatch that an effect's settings or a stored fold line role (addon.packaging.setRoleSwatch) name, or that a used tint or gradient swatch links to; a color, spot or process, when an image placed from a DCS file that the art shows has a spot plate of its name; every spot color while the art shows a linked image's preview because its file has not been read. None is never listed",
            has_doc,
            swatch_unused
        ),
        cmd!(
            "swatch.merge",
            "Merge Swatches",
            ["Window", "Swatches"],
            None,
            "{names: [two or more solid-colour swatches], name?: the merged swatch's name (one swatch kept)} keep the first (its name and colour) and delete the others; paints linked to them take its colour and link to it (or unlink when it isn't global), and gradient stops linked to them drop their process plates, as one undo step. When the kept swatch is global and carries no fold line role (addon.packaging.roles), it takes the role of the first merged swatch that carried one → {name, merged: [deleted names], relinked}",
            has_doc,
            swatch_merge
        ),
        cmd!(
            "swatch.makeGradient",
            "Make Gradient",
            ["Window", "Swatches"],
            None,
            "{names: [two or more solid-colour swatches, in stop order], name?: the new gradient swatch's name} create a linear gradient swatch with evenly spaced stops from the given solid-colour swatches (preserving global/spot links and tints), as one undo step → {name, stops}",
            has_doc,
            swatch_make_gradient
        ),
        cmd!(
            "swatch.ungroup",
            "Ungroup Color Group",
            ["Window", "Swatches"],
            None,
            "{name: colour group} move its swatches to the end of the ungrouped swatches and remove the group, as one undo step → {swatches: [names]}",
            has_doc,
            swatch_ungroup
        ),
        cmd!(
            "swatch.renameGroup",
            "Color Group Options",
            ["Window", "Swatches"],
            None,
            "{group: color group, name: its new name (trimmed)} rename a color group, as one undo step; its swatches, their colors and the art linked to them stay as they are. Swatches and color groups share one set of names, so a name another color group or a swatch has is an error, as is an empty name; the group's own name records no undo step. A drag still in progress becomes an undo step of its own first → {name}",
            has_doc,
            swatch_rename_group
        ),
        cmd!(
            "swatch.sortByKind",
            "Sort by Kind",
            ["Window", "Swatches"],
            None,
            "{} order the swatches of each list by kind (None first, then process colours, spot colours, gradients, patterns; colour groups stay after them), keeping their order within a kind, as one undo step",
            has_doc,
            swatch_sort_by_kind
        ),
        cmd!(
            "swatch.spotOptions",
            "Spot Colors",
            ["Window", "Swatches"],
            None,
            "{useLab?: bool (omitted: unchanged)} the document's Spot Colors options: spot colours defined in Lab show, print and export from their Lab values (true, the default: PDF Separation spaces get a Lab alternate) or from their working-CMYK equivalents (false: a DeviceCMYK alternate, matching older files). Art, gradient stops and tint swatches linked to Lab spot swatches take the chosen colour at their tint, as one undo step → {useLab, relinked: paints changed}",
            has_doc,
            swatch_spot_options
        ),
        cmd!(
            "swatch.editGroup",
            "Edit Color Group",
            ["Window", "Swatches"],
            None,
            "{group: colour group, colors: [colour] (hex, key, {c,m,y,k} or {l,a,b}; #rrggbbaa and #rgba are refused; the group's swatches take them in order, extra colours become new swatches, swatches past the end are removed; a null removes the swatch at that place; built-in swatches can't change; a color the swatch already has keeps its model, and a key that names the swatch's color, rounded to the key's steps, keeps the swatch's color unrounded), keepModel?: bool (as paint.setFill), rename?: new group name} rewrite a colour group as one undo step; art linked to its global swatches takes their new colours (and keeps its colour, unlinked, when its swatch goes), and art given a gradient swatch that goes or becomes a color keeps its gradient, unlinked → {name, swatches: [names], relinked}",
            has_doc,
            swatch_edit_group
        ),
    ]
}

fn swatch_new(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.new";
    let mode = optional_swatch_text(p, "mode", C)?;
    super::paint::check_keep_model(p, C)?;
    check_switches(p, &["spot", "global"], C)?;
    // Checked here too: `colors` is used without reading `swatch`.
    super::paint::swatch_name(p, C)?;
    let given = |k: &str| p.get(k).filter(|v| !v.is_null());
    check_paint_alone(p, C)?;
    let nested = given("paint");
    // The params that name the paint: those of `paint`, or the command's own.
    let source = nested.unwrap_or(p);
    super::paint::check_keep_model(source, C)?;
    let colors = match given("colors") {
        None => None,
        Some(v) => Some(v.as_array().ok_or_else(|| bad(C, "`colors` must be a list"))?),
    };
    let paints = match colors {
        Some(cs) => {
            let stored = |c: Color| if mode.is_some() { c } else { super::paint::new_color(s, p, c) };
            let cs: Vec<Paint> = cs
                .iter()
                .map(|c| match swatch_entry(s, c, C)? {
                    Some(paint) => Ok(paint),
                    None => color_value(c).map(|c| Paint::solid(stored(c))).ok_or_else(|| bad(C, "bad colour in `colors`")),
                })
                .collect::<Result<_>>()?;
            if cs.is_empty() {
                return Err(bad(C, "`colors` is empty"));
            }
            cs
        }
        None => {
            let paint = match swatch_paint(s, p, source, C)? {
                Some(paint) => paint,
                None if nested.is_some() => return Err(bad(C, "`paint` must give a color, swatch, gradient or pattern")),
                None => s.paint.shown(true),
            };
            // `tint` alone: that tint of the global colour the current fill links to.
            match (super::paint::tint_param(source, C)?, &paint) {
                (Some(t), Paint::Solid { swatch: Some(l), .. }) if !super::paint::names_swatch(source) => {
                    vec![s.doc()?.doc.tint_paint(l, t).ok_or_else(|| bad(C, format!("`{l}` isn't a global or spot colour")))?]
                }
                (Some(_), _) if !super::paint::names_swatch(source) => return Err(bad(C, "`tint` needs a global or spot colour")),
                _ => vec![paint],
            }
        }
    };
    let spot = bool_or(p, "spot", false);
    let global = spot || bool_or(p, "global", false);
    let group = optional_swatch_text(p, "group", C)?;
    let paints = paints
        .into_iter()
        .map(|paint| match paint {
            // A tint stays linked to its base: a tint swatch.
            Paint::Solid { swatch: Some(_), tint, .. } if tint < 1.0 && mode.is_none() && !global => Ok(paint),
            // The swatch holds the colour itself, not a link to the swatch it may have come from.
            Paint::Solid { color, .. } => Ok(Paint::solid(match mode {
                Some(m) => convert_to_mode(s, color, m, C)?,
                None => color,
            })),
            Paint::None => Err(bad(C, "a swatch needs a colour, gradient or pattern")),
            _ if spot || mode.is_some() || group.is_some() => Err(bad(C, "spot, mode and group apply to solid colours only")),
            paint @ (Paint::Gradient(_) | Paint::Pattern { .. }) => Ok(stored_paint(paint, source)),
        })
        .collect::<Result<Vec<_>>>()?;
    // A name applies to a single new swatch.
    let requested = name_param(p, "name", C)?.filter(|_| paints.len() == 1);
    // Saved steps make the swatches only: they don't depend on a library, or add to one again.
    let library = if s.replaying() { None } else { SwatchTarget::of(p, C)? };
    if library.is_some() && s.script_in_run {
        return Err(bad(C, "a script cannot change a library"));
    }
    let doc = &s.doc()?.doc;
    let no_group = |g: &str| bad(C, format!("no colour group `{g}`"));
    if let Some(g) = group.filter(|g| !doc.swatch_groups.iter().any(|x| x.name == *g)) {
        return Err(no_group(g));
    }
    let mut free = doc.free_swatch_names();
    let swatches: Vec<Swatch> = paints
        .into_iter()
        .map(|paint| {
            let name = match &requested {
                Some(n) => free.take(n),
                None => free.take_new(&paint),
            };
            // A tint swatch's kind is its base's.
            let tint = matches!(paint, Paint::Solid { swatch: Some(_), .. });
            Swatch { name, paint, global: global && !tint, spot: spot && !tint }
        })
        .collect();
    let names: Vec<String> = swatches.iter().map(|w| w.name.clone()).collect();
    let put = |d: &mut Document, swatches: Vec<Swatch>| {
        match group {
            Some(g) => d.swatch_groups.iter_mut().find(|x| x.name == g).ok_or_else(|| no_group(g))?.swatches.extend(swatches),
            None => d.swatches.extend(swatches),
        }
        Ok(())
    };
    // The library is saved first: one that can't be leaves the document without the swatches and
    // without an undo step. Before that, the same edit is tried and not kept, so that one the
    // document refuses leaves the library as it is.
    let added = match library {
        None => None,
        Some(to) => {
            let drop_edit = |stage: EditValidation<'_>| {
                if let EditValidation::BeforeCommit { commit, .. } = stage {
                    *commit = false;
                }
                Ok(())
            };
            s.edit_validated("New Swatch", |d, _| put(d, swatches.clone()), drop_edit)?;
            Some(add_swatches(s, &to, &swatches, C)?)
        }
    };
    s.edit("New Swatch", |d, _| put(d, swatches))?;
    let mut r = json!({ "name": names[0], "names": names });
    if let Some(added) = added {
        r["library"] = added;
    }
    Ok(r)
}

/// A `colors` entry of `swatch.new` or `swatch.newGroup` that names a color swatch,
/// `{swatch, tint?}`: the paint `paint.setFill {swatch, tint}` applies (a tint of a global or spot
/// color stays linked to it). `None` for an entry without `swatch`.
fn swatch_entry(s: &Session, v: &Value, cmd: &str) -> Result<Option<Paint>> {
    let Some(name) = v.get("swatch") else { return Ok(None) };
    let name = name.as_str().ok_or_else(|| bad(cmd, format!("`swatch` in `colors` must be a swatch name, not {name}")))?;
    let tint = super::paint::tint_param(v, cmd)?;
    super::paint::swatch_solid(&s.doc()?.doc, name, tint).map(Some).map_err(|e| bad(cmd, e))
}

/// Refuse a `paint` in the params `p` of `swatch.new` or `swatch.edit` next to another param that
/// names a paint (one that is not null, or a `none` of true), which would be dropped.
fn check_paint_alone(p: &Value, cmd: &str) -> Result<()> {
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    if !given("paint") {
        return Ok(());
    }
    let beside = ["colors", "color", "swatch", "gradient", "pattern", "tint"].into_iter().find(|k| given(k));
    match beside.or(switch_or(p, "none", false, cmd)?.then_some("none")) {
        Some(k) => Err(bad(cmd, format!("give `paint` or `{k}`, not both"))),
        None => Ok(()),
    }
}

/// The paint that `source` gives a swatch: the params `p` of `swatch.new` or `swatch.edit`, or
/// their `paint`. It takes the paint params of `paint.setFill`, and `pattern`, a pattern by name.
/// A color keeps its model with `keepModel` (the one in `source` goes before the one in `p`), and
/// with a `mode` in `p`, which converts it later. `None` when `source` gives no paint.
fn swatch_paint(s: &Session, p: &Value, source: &Value, cmd: &str) -> Result<Option<Paint>> {
    // Checked here too: a `pattern` is used without reading them.
    check_switches(source, &["none"], cmd)?;
    super::paint::swatch_name(source, cmd)?;
    let tint = super::paint::tint_param(source, cmd)?;
    if let Some(v) = source.get("pattern").filter(|v| !v.is_null()) {
        let name = v.as_str().ok_or_else(|| bad(cmd, "`pattern` must be a string"))?;
        if super::given(source, "patternMatrix").is_some() {
            return Err(bad(cmd, "a swatch keeps no placement: give `patternMatrix` to paint.setFill or paint.setStroke"));
        }
        return match s.doc()?.doc.pattern(name) {
            Some(_) if tint.is_some() => Err(bad(cmd, "`tint` needs a global or spot colour")),
            Some(_) => Ok(Some(pattern_paint(name))),
            None => Err(bad(cmd, format!("no pattern `{name}`"))),
        };
    }
    // A null `mode` counts as left out.
    let has_mode = !p["mode"].is_null() && super::recorded_text(p, "mode", cmd)?.is_some();
    let keeps = has_mode || bool_or(source, "keepModel", super::switch_or(p, "keepModel", false, cmd)?);
    if keeps { paint_from(s, &keeping_model(source)) } else { paint_from(s, source) }
}

/// A gradient or pattern `paint`, parsed from the paint params `p`, as a new or edited swatch
/// stores it.
fn stored_paint(paint: Paint, p: &Value) -> Paint {
    match paint {
        // A gradient given an `aspect` but no vector is placed on a box so that the swatch keeps
        // the aspect, as `paint.setFill` places it on each object.
        Paint::Gradient(ref g) if g.geom.is_none() && g.freeform.is_none() => {
            match super::gradient::place_paint(&paint, p, Some(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0))) {
                Paint::Gradient(g) => Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { swatch: None, ..*g })),
                other => other,
            }
        }
        // The swatch holds the gradient itself, not a link to the swatch it may have come from.
        // It keeps `geom`, which holds the aspect the swatch is applied with.
        Paint::Gradient(g) => Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { swatch: None, ..*g })),
        // The swatch holds the pattern untransformed, not the placement of the art it came from.
        Paint::Pattern { pattern, .. } => pattern_paint(&pattern),
        other => other,
    }
}

/// The `names` list and `name` parameters, without repeats; at least one is required.
pub(super) fn names_param(p: &Value, cmd: &str) -> Result<Vec<String>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut names: Vec<String> = vec![];
    for n in checked_swatch_names(p, "names", cmd)?.into_iter().chain(optional_swatch_text(p, "name", cmd)?.map(str::to_string)) {
        if seen.insert(n.clone()) {
            names.push(n);
        }
    }
    if names.is_empty() {
        return Err(bad(cmd, "give `name` or `names`"));
    }
    Ok(names)
}

/// Take swatches `names` out of the document in that order, as [`Document::remove_swatch`] for
/// each name in turn would, in one pass over the swatches: a name takes the first swatch of that
/// name still there (ungrouped first, then each colour group's) when `take` accepts it, and
/// nothing when `take` refuses it or no swatch has the name.
fn take_swatches(d: &mut Document, names: &[String], take: impl Fn(&Swatch) -> bool) -> Vec<Swatch> {
    let wanted: HashSet<&str> = names.iter().map(String::as_str).collect();
    // Each wanted name's swatches in lookup order: (list, index, accepted), where list 0 holds the
    // ungrouped swatches and list g + 1 colour group g's.
    let mut places: HashMap<&str, VecDeque<(usize, usize, bool)>> = HashMap::new();
    let lists = std::iter::once(&d.swatches[..]).chain(d.swatch_groups.iter().map(|g| &g.swatches[..]));
    for (l, list) in lists.enumerate() {
        for (i, w) in list.iter().enumerate() {
            if let Some(n) = wanted.get(w.name.as_str()) {
                places.entry(n).or_default().push_back((l, i, take(w)));
            }
        }
    }
    let mut picked: Vec<(usize, usize)> = vec![];
    for n in names {
        if let Some(q) = places.get_mut(n.as_str())
            && let Some(&(l, i, true)) = q.front()
        {
            q.pop_front();
            picked.push((l, i));
        }
    }
    if picked.is_empty() {
        return vec![];
    }
    let hit: HashSet<(usize, usize)> = picked.iter().copied().collect();
    let hit_lists: HashSet<usize> = picked.iter().map(|&(l, _)| l).collect();
    let mut taken: HashMap<(usize, usize), Swatch> = HashMap::with_capacity(picked.len());
    let mut split = |l: usize, list: &mut Vec<Swatch>| {
        for (i, w) in std::mem::take(list).into_iter().enumerate() {
            if hit.contains(&(l, i)) {
                taken.insert((l, i), w);
            } else {
                list.push(w);
            }
        }
    };
    // Both lists are copied on write, so each is only written when a swatch leaves it.
    if hit_lists.contains(&0) {
        split(0, &mut d.swatches);
    }
    if hit_lists.iter().any(|&l| l > 0) {
        for (g, group) in d.swatch_groups.iter_mut().enumerate() {
            if hit_lists.contains(&(g + 1)) {
                split(g + 1, &mut group.swatches);
            }
        }
    }
    picked.iter().filter_map(|k| taken.remove(k)).collect()
}

/// Drop the sources of the tints of swatches that `d` no longer has, so that a new swatch of the same
/// name doesn't take one ([`Document::tint_sources`]).
fn drop_tint_sources(d: &mut Document) {
    if d.tint_sources.is_empty() {
        return;
    }
    let left: HashSet<String> = d.swatches_iter().filter(|w| d.tint_sources.contains_key(&w.name)).map(|w| w.name.clone()).collect();
    if left.len() < d.tint_sources.len() {
        d.tint_sources.retain(|name, _| left.contains(name));
    }
}

fn swatch_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.delete";
    let names = names_param(p, C)?;
    check_switches(p, &["unlink"], C)?;
    let d = &s.doc()?.doc;
    let by_name = swatches_by_name(d);
    // Global swatches going away (named ones and those in named groups): their links are dropped.
    let mut global: HashSet<String> = HashSet::new();
    // The names whose first swatch, the one the name finds, goes away.
    let mut removed: BTreeSet<String> = BTreeSet::new();
    // Gradient swatches going away: the paints given their gradient drop the name.
    let mut ramps: HashSet<String> = HashSet::new();
    for n in &names {
        // Every group of the name goes away, and the swatch of the name too.
        let mut groups = d.swatch_groups.iter().filter(|g| g.name == *n).peekable();
        let swatch = by_name.get(n.as_str()).copied();
        let swatches: Vec<&Swatch> = if groups.peek().is_some() {
            groups.flat_map(|g| g.swatches.iter()).chain(swatch.filter(|w| !w.is_reserved())).collect()
        } else {
            vec![swatch.ok_or_else(|| bad(C, format!("no swatch or colour group `{n}`")))?]
        };
        if swatches.iter().any(|w| w.is_reserved()) {
            return Err(bad(C, format!("`{n}` can't be deleted")));
        }
        global.extend(swatches.iter().filter(|w| w.global).map(|w| w.name.clone()));
        removed.extend(swatches.iter().filter(|w| by_name.get(w.name.as_str()).is_some_and(|f| std::ptr::eq(*f, **w))).map(|w| w.name.clone()));
        ramps.extend(swatches.iter().filter(|w| matches!(w.paint, Paint::Gradient(_))).map(|w| w.name.clone()));
    }
    // A link finds a name's first swatch, so it stays when that swatch does.
    global.retain(|n| removed.contains(n));
    ramps.retain(|n| removed.contains(n));
    if !bool_or(p, "unlink", true) {
        global.clear();
        ramps.clear();
    }
    let ramp = |n: &str| ramps.contains(n);
    let colorized_ok = super::paint::check_colorized(d).is_ok();
    let unlinked = s.edit("Delete Swatch", |d, _| {
        let named: HashSet<&str> = names.iter().map(String::as_str).collect();
        d.swatch_groups.retain(|g| !named.contains(g.name.as_str()));
        take_swatches(d, &names, |_| true);
        drop_tint_sources(d);
        let mut unlinked = map_swatch_links(d, &mut |_, link, _| unlink(&global, link));
        if !ramps.is_empty() {
            unlinked += relink_ramps(d, &ramp, None);
        }
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(C, e))?;
        Ok(unlinked)
    })?;
    s.record_swatch_replacements(removed.iter())?;
    unlink_default_paints(s, &global)?;
    if !ramps.is_empty() {
        map_default_paints_by(s, &mut |p| relink_ramp(p, &ramp, None))?;
    }
    Ok(json!({"deleted": names, "unlinked": unlinked}))
}

/// The colours of the art `ids` for a new colour group, in paint order: the swatches that linked
/// colours belong to (added to `swatches` once each) and the other colours (added to `colors` once
/// each). A tint (a linked colour that differs from its swatch's) brings its swatch, and with
/// `tints` its own colour too. Links to missing swatches count as unlinked.
fn artwork_colors(d: &Document, ids: &[NodeId], tints: bool, swatches: &mut Vec<String>, colors: &mut Vec<Color>) {
    let by_name = swatches_by_name(d);
    let mut seen_swatches: HashSet<String> = swatches.iter().cloned().collect();
    let mut seen_colors: HashSet<ColorKey> = colors.iter().filter_map(color_key).collect();
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        node_colors(n, &mut |c, link| {
            let sw = link.and_then(|l| by_name.get(l).copied()).filter(|w| w.paint.color().is_some());
            if let Some(w) = sw
                && !seen_swatches.contains(&w.name)
            {
                seen_swatches.insert(w.name.clone());
                swatches.push(w.name.clone());
            }
            let own = sw.is_none_or(|w| tints && w.paint.color() != Some(*c));
            // A color with a NaN component equals no color, so it is never already listed.
            if own && color_key(c).is_none_or(|k| seen_colors.insert(k)) {
                colors.push(*c);
            }
        });
    }
}

/// Every swatch by name, as [`Document::swatch`] finds it: the first swatch of each name, and the
/// built-in Registration swatch when no swatch has its name.
fn swatches_by_name(d: &Document) -> HashMap<&str, &Swatch> {
    let mut by_name = HashMap::new();
    for w in d.swatches_iter().chain([vectorcraft_color::swatch::registration()]) {
        by_name.entry(w.name.as_str()).or_insert(w);
    }
    by_name
}

/// A color's model and the bits of its components, with -0.0 read as 0.0: two keys are equal
/// exactly when the colors are equal (`==`). `None` for a color with a NaN component, which
/// equals no color.
type ColorKey = (u8, [u32; 4]);

fn color_key(c: &Color) -> Option<ColorKey> {
    let (model, v) = match *c {
        Color::Rgb { r, g, b } => (0, [r, g, b, 0.0]),
        Color::Cmyk { c, m, y, k } => (1, [c, m, y, k]),
        Color::Gray { k } => (2, [k, 0.0, 0.0, 0.0]),
        Color::Lab { l, a, b } => (3, [l, a, b, 0.0]),
    };
    Some((model, [float_key(v[0])?, float_key(v[1])?, float_key(v[2])?, float_key(v[3])?]))
}

/// The bits of `v`, with -0.0 read as 0.0, so keys are equal exactly when the values are; `None`
/// for NaN.
fn float_key(v: f32) -> Option<u32> {
    if v.is_nan() {
        None
    } else if v == 0.0 {
        Some(0)
    } else {
        Some(v.to_bits())
    }
}

/// A gradient stop's offset, color, opacity, midpoint, swatch link, tint and process plates, as
/// keys.
type StopKey<'a> = (u32, ColorKey, u32, u32, Option<&'a str>, u32, Option<[u32; 4]>);

/// A gradient's kind, method, dither, spread and count as it paints them, midpoint curve, and stops,
/// as keys.
type GradientKey<'a> = (u8, u8, bool, (vectorcraft_color::GradientSpread, u32), vectorcraft_color::MidpointCurve, Vec<StopKey<'a>>);

/// A key that is equal for two gradients exactly when the gradients are equal (`==`), apart from
/// a count that a gradient which pads does not use ([`Gradient::painted_spread`]); `None` when any
/// of its numbers is NaN, so the gradient equals no gradient.
fn gradient_key(g: &Gradient) -> Option<GradientKey<'_>> {
    let kind = match g.kind {
        GradientKind::Linear => 0,
        GradientKind::Radial => 1,
        GradientKind::Freeform => 2,
        GradientKind::Conic => 3,
        GradientKind::Diamond => 4,
        GradientKind::Contour => 5,
    };
    let method = match g.method {
        GradientMethod::Classic => 0,
        GradientMethod::Perceptual => 1,
        GradientMethod::HueClockwise => 2,
        GradientMethod::HueCounterclockwise => 3,
    };
    Some((kind, method, g.dither, g.painted_spread(), g.painted_midpoints(), g.stops.iter().map(stop_key).collect::<Option<_>>()?))
}

/// A stop's key for [`gradient_key`]; `None` when any of its numbers is NaN.
fn stop_key(s: &GradientStop) -> Option<StopKey<'_>> {
    let plates = match s.plates {
        Some(p) => Some([float_key(p[0])?, float_key(p[1])?, float_key(p[2])?, float_key(p[3])?]),
        None => None,
    };
    Some((float_key(s.offset)?, color_key(&s.color)?, float_key(s.opacity)?, float_key(s.midpoint)?, s.swatch.as_deref(), float_key(s.tint)?, plates))
}

/// Link the solid paints in the subtrees of `ids` whose color is one of `links`' to that swatch
/// (the first one listed for the color), unless they already link to an existing swatch or to the
/// built-in Registration swatch. Returns the number of paints linked.
fn link_colors(d: &mut Document, ids: &[NodeId], links: &[(Color, String)]) -> usize {
    if links.is_empty() {
        return 0;
    }
    let live: HashSet<String> = d.swatches_iter().chain([vectorcraft_color::swatch::registration()]).map(|w| w.name.clone()).collect();
    let mut by_color: HashMap<ColorKey, &String> = HashMap::new();
    for (c, n) in links {
        if let Some(k) = color_key(c) {
            by_color.entry(k).or_insert(n);
        }
    }
    d.map_solid_paints_in(ids, &mut |c, link, _| {
        if link.as_ref().is_some_and(|l| live.contains(l)) {
            return false;
        }
        match color_key(c).and_then(|k| by_color.get(&k)) {
            Some(n) => {
                *link = Some((*n).clone());
                true
            }
            None => false,
        }
    })
}

fn swatch_new_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.newGroup";
    let mut names = checked_swatch_names(p, "swatches", C)?;
    super::paint::check_keep_model(p, C)?;
    check_switches(p, &["fromArtwork", "toGlobal", "includeTints"], C)?;
    // A `{swatch, tint}` entry below 100% becomes a tint swatch linked to its base; any other
    // entry becomes a process color swatch.
    let colors: Vec<Paint> = optional_swatch_list(p, "colors", C)?
        .map(|a| {
            a.iter()
                .map(|v| match swatch_entry(s, v, C)? {
                    Some(paint @ Paint::Solid { swatch: Some(_), tint, .. }) if tint < 1.0 => Ok(paint),
                    Some(paint) => paint.color().map(Paint::solid).ok_or_else(|| bad(C, format!("bad color {v}"))),
                    None => color_value(v).map(|c| Paint::solid(super::paint::new_color(s, p, c))).ok_or_else(|| bad(C, format!("bad color {v}"))),
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    let from_art = bool_or(p, "fromArtwork", false);
    let to_global = from_art && bool_or(p, "toGlobal", true);
    let tints = bool_or(p, "includeTints", false);
    let requested = name_param(p, "name", C)?;
    let (name, members, linked) = s.edit("New Color Group", |d, sel| {
        // New swatches: (paint, global).
        let mut new: Vec<(Paint, bool)> = colors.iter().map(|c| (c.clone(), false)).collect();
        if from_art {
            if sel.objects.is_empty() {
                return Err(bad(C, "select artwork to make a group of its colours"));
            }
            let mut art = vec![];
            artwork_colors(d, &sel.objects, tints, &mut names, &mut art);
            new.extend(art.into_iter().map(|c| (Paint::solid(c), to_global)));
        }
        let name = d.free_swatch_name(requested.as_deref().unwrap_or("Color Group"));
        // Colour groups hold solid colours only.
        let swatches = take_swatches(d, &names, |sw| matches!(sw.paint, Paint::Solid { .. }));
        let mut group = SwatchGroup { name: name.clone(), swatches };
        // The global swatches made from the art's colours, which its unlinked paints link to.
        let mut links: Vec<(Color, String)> = vec![];
        let mut free = d.free_swatch_names();
        free.insert(&name);
        group.swatches.iter().for_each(|sw| free.insert(&sw.name));
        for (paint, global) in new {
            // A tint swatch is named "Name 40%", a colour after its values.
            let nm = free.take_new(&paint);
            if global && let Some(c) = paint.color() {
                links.push((c, nm.clone()));
            }
            group.swatches.push(Swatch { name: nm, paint, global, spot: false });
        }
        let members: Vec<String> = group.swatches.iter().map(|w| w.name.clone()).collect();
        d.swatch_groups.push(group);
        let linked = link_colors(d, &sel.objects, &links);
        Ok((name, members, linked))
    })?;
    Ok(json!({"name": name, "swatches": members, "linked": linked}))
}

/// The name of the item that items moving to index `to` of `list` go before: the first one at or
/// after `to` that isn't moving (`None`: the end).
pub(super) fn anchor<T>(list: &[T], to: Option<usize>, moving: &[String], name: impl Fn(&T) -> &str) -> Option<String> {
    list.iter().skip(to?).map(&name).find(|n| !moving.iter().any(|m| m == n)).map(str::to_string)
}

/// Insert `items` into `list` before the item named `anchor` (at the end without one).
fn insert_before<T>(list: &mut Vec<T>, items: Vec<T>, anchor: Option<&str>, name: impl Fn(&T) -> &str) {
    let at = anchor.and_then(|a| list.iter().position(|x| name(x) == a)).unwrap_or(list.len());
    list.splice(at..at, items);
}

fn swatch_move(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.move";
    check_numbers(p, &["to"], C)?;
    let names = names_param(p, C)?;
    let to = recorded_index(p, "to", C)?;
    let group = optional_swatch_text(p, "group", C)?.map(str::to_string);
    let moved = names.len();
    s.edit("Move Swatch", |d, _| {
        let is_group = |d: &Document, n: &str| d.swatch_groups.iter().any(|g| g.name == n);
        if names.iter().all(|n| is_group(d, n)) {
            if group.is_some() {
                return Err(bad(C, "colour groups can't go into colour groups"));
            }
            let at = anchor(&d.swatch_groups, to, &names, |g| &g.name);
            let mut items = vec![];
            for n in &names {
                if let Some(i) = d.swatch_groups.iter().position(|g| g.name == *n) {
                    items.push(d.swatch_groups.remove(i));
                }
            }
            insert_before(&mut d.swatch_groups, items, at.as_deref(), |g| &g.name);
            return Ok(());
        }
        let by_name = swatches_by_name(d);
        for n in &names {
            let sw = by_name.get(n.as_str()).ok_or_else(|| bad(C, format!("no swatch `{n}` (swatches and colour groups move separately)")))?;
            if sw.is_reserved() {
                return Err(bad(C, format!("`{n}` can't be moved")));
            }
            if group.is_some() && sw.paint.color().is_none() {
                return Err(bad(C, format!("`{n}`: colour groups hold solid colours only")));
            }
        }
        let dest = match &group {
            Some(g) => Some(d.swatch_groups.iter().position(|x| x.name == *g).ok_or_else(|| bad(C, format!("no colour group `{g}`")))?),
            None => None,
        };
        fn list(d: &mut Document, dest: Option<usize>) -> &mut Vec<Swatch> {
            match dest {
                Some(i) => &mut d.swatch_groups[i].swatches,
                None => &mut d.swatches,
            }
        }
        let at = anchor(list(d, dest), to, &names, |w| &w.name);
        let items = take_swatches(d, &names, |_| true);
        insert_before(list(d, dest), items, at.as_deref(), |w| &w.name);
        Ok(())
    })?;
    Ok(json!({ "moved": moved }))
}

fn swatch_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let name = optional_swatch_text(p, "name", "swatch.duplicate")?.ok_or_else(|| bad("swatch.duplicate", "missing name"))?.to_string();
    let new = s.edit("Duplicate Swatch", |d, _| {
        let src = d.swatch(&name).cloned().ok_or_else(|| EngineError::Other(format!("no swatch `{name}`")))?;
        if src.is_reserved() {
            return Err(bad("swatch.duplicate", format!("`{name}` can't be duplicated")));
        }
        let nm = d.free_swatch_name(&format!("{name} copy"));
        let copy = Swatch { name: nm.clone(), ..src };
        if let Some(pos) = d.swatches.iter().position(|sw| sw.name == name) {
            d.swatches.insert(pos + 1, copy);
        } else if let Some(g) = d.swatch_groups.iter_mut().find(|g| g.swatches.iter().any(|sw| sw.name == name)) {
            let pos = g.swatches.iter().position(|sw| sw.name == name).unwrap_or(0);
            g.swatches.insert(pos + 1, copy);
        }
        if let Some(source) = d.tint_sources.get(&name).copied() {
            d.tint_sources.insert(nm.clone(), source);
        }
        Ok(nm)
    })?;
    Ok(json!({"name": new}))
}

/// Optional swatch strings retain the existing null-as-omitted behavior.
fn optional_swatch_text<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    if p.get(key).is_some_and(Value::is_null) { Ok(None) } else { text_param(p, key, cmd) }
}

fn optional_swatch_list<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a Vec<Value>>> {
    p.get(key).filter(|v| !v.is_null()).map(|v| v.as_array().ok_or_else(|| bad(cmd, format!("`{key}` must be a list")))).transpose()
}

fn checked_swatch_names(p: &Value, key: &str, cmd: &str) -> Result<Vec<String>> {
    optional_swatch_list(p, key, cmd)?
        .into_iter()
        .flatten()
        .map(|v| v.as_str().map(str::to_string).ok_or_else(|| bad(cmd, format!("`{key}` must contain only strings"))))
        .collect()
}

/// A trimmed, non-empty name parameter.
fn name_param(p: &Value, key: &str, cmd: &str) -> Result<Option<String>> {
    Ok(optional_swatch_text(p, key, cmd)?.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string))
}

/// `c` converted to a Swatch Options colour mode through the color settings of the document in
/// front ([`super::paint::front_cms`]; HSB is an RGB view; Web snaps each channel to a multiple of
/// 0x33).
fn convert_to_mode(s: &Session, c: Color, mode: &str, cmd: &str) -> Result<Color> {
    use vectorcraft_color::cms::Model;
    let cms = super::paint::front_cms(s);
    let to = |m: Model| cms.convert(&c, m, cms.settings().intent);
    Ok(match mode.to_ascii_lowercase().as_str() {
        "gray" | "grayscale" => to(Model::Gray),
        "rgb" | "hsb" => to(Model::Rgb),
        "cmyk" => to(Model::Cmyk),
        "lab" => to(Model::Lab),
        "web" => {
            let snap = |v: f32| (v.clamp(0.0, 1.0) * 5.0).round() / 5.0;
            let [r, g, b] = to(Model::Rgb).to_rgb_uncalibrated();
            Color::rgb(snap(r), snap(g), snap(b))
        }
        other => return Err(bad(cmd, format!("unknown mode `{other}` (gray, rgb, hsb, lab, cmyk or web)"))),
    })
}

/// Paint params `p` with `keepModel: true`, for a color given with a `mode`: [`convert_to_mode`]
/// converts it, and the document's color mode does not convert it first.
fn keeping_model(p: &Value) -> Value {
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        o.insert("keepModel".into(), Value::Bool(true));
    }
    q
}

/// How a swatch edit reaches the solid paints linked to swatch `from`.
struct Relink {
    from: String,
    /// The swatch's name after the edit.
    to: String,
    /// The colour paints linked to the global swatch now show ([`Document::own_ink`]); they
    /// take it at their tint.
    color: Option<InkColor>,
    /// How the gradient stops follow that print the swatch's ink with process plates.
    mixes: MixedStops,
    /// false: drop the links (the swatch stopped being global); paints keep their colour.
    keep: bool,
}

/// Apply the first of `relinks` that changes them to the linked colors of `p`; true when `p` changed.
fn relink_paint(p: &mut Paint, relinks: &[Relink]) -> bool {
    p.map_links_mixing(&mut |c, l, t| relinks.iter().any(|r| r.apply(c, l, t)), &|stop| {
        relinks.iter().find(|r| stop.swatch.as_deref() == Some(r.to.as_str()))?.mixes.color(stop)
    })
}

impl Relink {
    /// Apply to one linked colour; true when it changed.
    fn apply(&self, c: &mut Color, link: &mut Option<String>, tint: &mut f32) -> bool {
        if link.as_deref() != Some(self.from.as_str()) {
            return false;
        }
        if !self.keep {
            *link = None;
            return true;
        }
        let renamed = self.to != self.from;
        if renamed {
            *link = Some(self.to.clone());
        }
        let new = self.color.map(|n| n.tinted(*tint));
        let recolored = new.is_some_and(|n| n != *c);
        if let Some(n) = new {
            *c = n;
        }
        renamed || recolored
    }

    /// Whether a linked paint of the document or of new art changes.
    fn changes(&self, s: &Session) -> Result<bool> {
        let this = std::slice::from_ref(self);
        let (mut d, mut paint) = (s.doc()?.doc.as_ref().clone(), s.paint.clone());
        Ok(map_swatch_paints(&mut d, &mut |p| relink_paint(p, this)) > 0 || default_paints(&mut paint).any(|p| relink_paint(p, this)))
    }

    fn defaults(&self, s: &mut Session, clear_sources: bool) -> Result<()> {
        map_default_paints_by(s, &mut |p| {
            let cleared = clear_sources && clear_stop_sources(p, &self.from);
            relink_paint(p, std::slice::from_ref(self)) | cleared
        })
    }
}

/// Apply a swatch-link rewrite to the fill and stroke new art takes and to the paints of its
/// template appearance, except during a live preview (Cancel rolls the document back, not the
/// session). A `command.batch` step rewrites them as the command run on its own does: a failed
/// batch, and a canceled batch preview, put back the paints the batch started with. A change is
/// recorded with the step just made, so Undo and Redo put these paints back with the document.
pub(super) fn map_default_paints(s: &mut Session, f: &mut LinkFn) -> Result<()> {
    map_default_paints_by(s, &mut |p| p.map_links(f))
}

/// [`map_default_paints`] with `f` applied to each whole paint; `f` returns true when it changed it.
pub(super) fn map_default_paints_by(s: &mut Session, f: &mut dyn FnMut(&mut Paint) -> bool) -> Result<()> {
    if s.in_interaction() && s.batch_stash.is_none() {
        return Ok(());
    }
    let start = super::colormgmt::new_art_colors_before(s)?;
    let mut changed = false;
    for p in default_paints(&mut s.paint) {
        changed |= f(p);
    }
    if changed {
        super::colormgmt::record_new_art_colors(s, start)?;
        // The step takes the paints the command finally leaves, after the selection's appearance
        // is inherited.
        let st = s.doc()?;
        if st.interaction.is_none() {
            let uid = st.uid;
            s.batch_paint_docs.push(uid);
        }
    }
    Ok(())
}

/// The fill and stroke new art takes and the paints of its template appearance.
fn default_paints(pd: &mut vectorcraft_tools::PaintDefaults) -> impl Iterator<Item = &mut Paint> {
    let template = pd.appearance.iter_mut().flat_map(|a| a.items.iter_mut()).map(|it| match it {
        vectorcraft_doc::AppearanceItem::Fill(f) => &mut f.paint,
        vectorcraft_doc::AppearanceItem::Stroke(s) => &mut s.paint,
    });
    [&mut pd.fill, &mut pd.stroke].into_iter().chain(template)
}

/// Apply a swatch-link rewrite ([`Paint::map_links`]) to the paints that [`map_swatch_paints`] takes.
pub(super) fn map_swatch_links(d: &mut Document, f: &mut LinkFn) -> usize {
    map_swatch_paints(d, &mut |p| p.map_links(f))
}

/// Apply `change` to each whole solid or gradient paint of the document ([`Document::map_paints`]) and of
/// the art of the brushes in its library, which is stored again only when a brush's paint changed. A Hue Shift
/// key that was the color of a recolored paint takes the paint's new color. The legend labels in a
/// pie's wedges take the contrast a redraw gives them where a wedge turned dark or light
/// ([`follow_wedge_shades`]). Returns the number of changed paints, those labels not counted.
/// Stored entries are stored again as they were read, except that a brush whose paint changed is
/// merged into its entry ([`merge_stored`]), so fields the brush definition does not read are kept
/// at every level. `change` returns true when it changed the paint.
pub(super) fn map_swatch_paints(d: &mut Document, change: &mut dyn FnMut(&mut Paint) -> bool) -> usize {
    let mut f = |p: &Paint| {
        let mut p = matches!(p, Paint::Solid { .. } | Paint::Gradient(_)).then(|| p.clone())?;
        change(&mut p).then_some(p)
    };
    let n = recolor_with_wedge_labels(d, |d| d.map_paints(&mut f));
    let mode = d.color_mode;
    n + edit_brush_library(d, &mut |b| {
        let shades: Vec<_> = b.art().into_iter().map(wedge_shades).collect();
        let in_brush = map_brush_paints(b, &mut f);
        if in_brush > 0 {
            let mut masks = RestoredMasks::default();
            b.art_mut().into_iter().zip(&shades).for_each(|(art, was)| follow_wedge_shades(art, was, mode, &mut masks));
        }
        in_brush
    })
}

/// [`map_swatch_paints`] for the art of brush `b` and its Hue Shift key, without the legend labels
/// of pies in it.
fn map_brush_paints(b: &mut vectorcraft_brush::Brush, f: &mut PaintFn) -> usize {
    use vectorcraft_brush::{BrushKind, Colorization};
    let key = match b.kind.colorization() {
        Colorization::HueShift { key } => Some(key),
        _ => None,
    };
    let before = key.map(|_| art_paint_colors(b.art()));
    let in_brush = b.art_mut().into_iter().map(|art| map_node_paints(art, &mut *f)).sum::<usize>();
    let (Some(key), Some(before)) = (key, before) else { return in_brush };
    // Colors are compared by hex value, as `art_colors` (Brush Options' key colors) lists them.
    let same = |a: &Color, b: &Color| a.to_hex() == b.to_hex();
    let after = art_paint_colors(b.art());
    // The key moves when the art's fills and strokes (not opacity masks) had the key color and
    // none has it now, to the first new color of a paint that had it.
    let moved = before.iter().any(|c| same(c, &key)) && !after.iter().any(|c| same(c, &key));
    let new_key = before.iter().zip(&after).find(|(o, _)| same(o, &key)).map(|(_, n)| *n);
    if let Some(key) = new_key.filter(|_| moved) {
        let c = match &mut b.kind {
            BrushKind::Art(a) => &mut a.colorization,
            BrushKind::Scatter(s) => &mut s.colorization,
            BrushKind::Pattern(p) => &mut p.colorization,
            BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => return in_brush,
        };
        *c = Colorization::HueShift { key };
    }
    in_brush
}

/// Give the gradient paint `p` the gradient swatch link `to` when it is linked to one that `from`
/// takes; true when it did.
pub(super) fn relink_ramp(p: &mut Paint, from: &dyn Fn(&str) -> bool, to: Option<&str>) -> bool {
    let Paint::Gradient(g) = p else { return false };
    let named = g.swatch.as_deref().is_some_and(from);
    if named {
        g.swatch = to.map(str::to_string);
    }
    named
}

/// [`relink_ramp`] on every paint of the document and of the brushes in its library. Returns the
/// number of changed paints.
pub(super) fn relink_ramps(d: &mut Document, from: &dyn Fn(&str) -> bool, to: Option<&str>) -> usize {
    map_all_paints(d, &mut |p| {
        let mut p = matches!(p, Paint::Gradient(g) if g.swatch.as_deref().is_some_and(from)).then(|| p.clone())?;
        relink_ramp(&mut p, from, to).then_some(p)
    })
}

/// Apply a paint rewrite ([`Document::map_paints`]) to the document and to the art of the brushes
/// in its library ([`edit_brush_library`]). Returns the number of changed paints.
pub(super) fn map_all_paints(d: &mut Document, f: &mut PaintFn) -> usize {
    let n = d.map_paints(f);
    n + edit_brush_library(d, &mut |b| b.art_mut().into_iter().map(|art| map_node_paints(art, &mut *f)).sum())
}

/// Apply `edit` to each brush of the document's library, the stored entries or, with none stored,
/// the built-in library; `edit` returns how many paints of the brush's art it changed. The library
/// is stored again only when a brush's paint changed. Stored entries are stored again as they were
/// read, except that a brush whose paint changed is merged into its entry ([`merge_stored`]), so
/// fields the brush definition does not read are kept at every level. Returns the number of
/// changed paints.
fn edit_brush_library(d: &mut Document, edit: &mut dyn FnMut(&mut vectorcraft_brush::Brush) -> usize) -> usize {
    use vectorcraft_brush::Brush;
    // Each stored entry, its brush when it parses, the brush as written before the edit (only
    // when its paint changed), and whether its paint changed.
    let mut lib: Vec<(Value, Option<Brush>, Value, bool)> = match d.unknown.get(vectorcraft_brush::DOC_KEY) {
        Some(v) => v.as_array().into_iter().flatten().map(|e| (e.clone(), Brush::from_json(e.clone()).ok(), Value::Null, false)).collect(),
        None => {
            vectorcraft_brush::library(d).into_iter().map(|b| (serde_json::to_value(&b).unwrap_or_default(), Some(b), Value::Null, false)).collect()
        }
    };
    let mut in_brushes = 0;
    for (_, b, base, changed) in lib.iter_mut() {
        let Some(b) = b else { continue };
        let before_edit = serde_json::to_value(&*b).unwrap_or_default();
        let in_brush = edit(b);
        *changed = in_brush > 0;
        if *changed {
            *base = before_edit;
        }
        in_brushes += in_brush;
    }
    if in_brushes > 0 {
        let lib = lib
            .into_iter()
            .map(|(raw, b, base, changed)| match b.filter(|_| changed) {
                Some(b) => merge_stored(raw, &base, serde_json::to_value(b).unwrap_or_default()),
                None => raw,
            })
            .collect();
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), Value::Array(lib));
    }
    in_brushes
}

/// `new` (a definition as written after an edit) with the parts of `raw` (its stored entry) that
/// `base` (the definition as read from `raw` and written before the edit) does not hold. An object
/// keeps the fields of `raw` that `base` leaves out, and drops the fields that `base` holds and
/// `new` leaves out. An array takes the length of `new`, each element merged with the one it was in
/// `raw`: the one with its `id`, as elements before it may have gone, else the one at the same index.
/// An element whose `id` is new to the array has none. An object's automatic layer name under its earlier key is dropped when
/// `base` holds it: a definition with both keys can't be read.
pub(super) fn merge_stored(raw: Value, base: &Value, new: Value) -> Value {
    match (raw, new) {
        (Value::Object(mut raw), Value::Object(new)) => {
            if base.get("auto_layer_name").is_some() {
                raw.remove("eps_page_layer");
            }
            let mut out = serde_json::Map::new();
            for (k, v) in new {
                let v = match raw.remove(&k) {
                    Some(r) => merge_stored(r, base.get(k.as_str()).unwrap_or(&Value::Null), v),
                    None => v,
                };
                out.insert(k, v);
            }
            out.extend(raw.into_iter().filter(|(k, _)| base.get(k.as_str()).is_none()));
            Value::Object(out)
        }
        (Value::Array(mut raw), Value::Array(new)) => {
            let id = |v: &Value| v.get("id").and_then(Value::as_u64);
            // Where each id is in `base`, which holds the elements of `raw` in their order; `None` for
            // an id that several have.
            let mut places: HashMap<u64, Option<usize>> = HashMap::new();
            for (i, v) in base.as_array().into_iter().flatten().enumerate() {
                if let Some(id) = id(v) {
                    places.entry(id).and_modify(|place| *place = None).or_insert(Some(i));
                }
            }
            let merged = new.into_iter().enumerate().map(|(i, v)| {
                let place = match id(&v).filter(|_| !places.is_empty()) {
                    Some(id) => places.get(&id).map(|place| place.unwrap_or(i)),
                    None => Some(i),
                };
                match place.and_then(|i| Some((i, raw.get_mut(i)?))) {
                    Some((i, r)) => merge_stored(r.take(), base.get(i).unwrap_or(&Value::Null), v),
                    None => v,
                }
            });
            Value::Array(merged.collect())
        }
        (_, new) => new,
    }
}

/// The solid colors of the fills and strokes under `nodes` (type runs' fills and strokes included,
/// opacity masks left out), in tree order and with repeats, the paints [`vectorcraft_brush::art_colors`]
/// counts.
fn art_paint_colors(nodes: Vec<&vectorcraft_doc::Node>) -> Vec<Color> {
    fn walk(n: &vectorcraft_doc::Node, out: &mut Vec<Color>) {
        for it in &n.appearance.items {
            let (visible, paint) = match it {
                vectorcraft_doc::AppearanceItem::Fill(f) => (f.visible, &f.paint),
                vectorcraft_doc::AppearanceItem::Stroke(s) => (s.visible, &s.paint),
            };
            out.extend(paint.color().filter(|_| visible));
        }
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            for r in &t.runs {
                let stroke = (r.style.stroke_width > 0.0).then_some(&r.style.stroke);
                out.extend([Some(&r.style.fill), stroke].into_iter().flatten().filter_map(Paint::color));
            }
        }
        for c in n.children().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = vec![];
    for n in nodes {
        walk(n, &mut out);
    }
    out
}

#[derive(Default)]
struct RasterPlateRename {
    keys: BTreeMap<String, String>,
    blobs: BTreeMap<String, ImageBlob>,
}

fn plan_raster_plate_rename(d: &Document, name: &str, to: &str, cmd: &str) -> Result<RasterPlateRename> {
    let mut plan = RasterPlateRename::default();
    if to == name {
        return Ok(plan);
    }
    let mut keys = HashSet::new();
    let mut linked = HashSet::new();
    let mut mapped_target = false;
    super::links::visit_plate_images(d, |image| {
        if let Some(link) = &image.link {
            linked.insert(image.key.clone());
            mapped_target |= super::links::mapped_plate_names(link).any(|target| target == to);
        } else {
            keys.insert(image.key.clone());
        }
    });
    let taken = keys.iter().chain(&linked).filter_map(|key| d.images.get(key)).any(|blob| blob.spot_plates().iter().any(|(plate, _)| plate == to));
    if mapped_target || taken {
        return Err(bad(cmd, format!("an image plate already uses `{to}`")));
    }
    let names = BTreeMap::from([(name.to_owned(), to.to_owned())]);
    for key in keys {
        if let Some(blob) = d.images.get(&key).filter(|blob| blob.spot_plates().iter().any(|(plate, _)| plate == name)) {
            if linked.contains(&key) {
                return Err(bad(cmd, format!("image plate `{name}` is also used by a linked image")));
            }
            if vectorcraft_color::cms::PROCESS_PLATES.contains(&to) {
                return Err(bad(cmd, format!("`{to}` is a process plate name")));
            }
            let Ok(Some(renamed)) = super::links::rename_image_plates(blob, &names) else {
                return Err(bad(cmd, format!("image plate `{name}` cannot be renamed to `{to}`")));
            };
            let content_key = renamed.content_key();
            let conflicts = |other: &ImageBlob| !other.is_proxy() && other.bytes != renamed.bytes;
            if d.images.get(&content_key).is_some_and(conflicts) || plan.blobs.get(&content_key).is_some_and(conflicts) {
                return Err(bad(cmd, format!("image plate `{name}` cannot be stored after renaming it to `{to}`")));
            }
            plan.keys.insert(key, content_key.clone());
            plan.blobs.insert(content_key, renamed);
        }
    }
    Ok(plan)
}

/// A mixed spot/process stop's ink identity, independent of geometry, opacity and tint.
type MixedInkKey<'a> = (&'a str, [u32; 4]);
type MixedStopKey<'a> = (MixedInkKey<'a>, u32, ColorKey);

fn mixed_stop_key<'a>(stop: &'a GradientStop, color: &Color, tint_percent: f32) -> Option<MixedStopKey<'a>> {
    let plates = stop.plates?;
    let inks = (stop.swatch.as_deref()?, [float_key(plates[0])?, float_key(plates[1])?, float_key(plates[2])?, float_key(plates[3])?]);
    Some((inks, float_key(tint_percent)?, color_key(color)?))
}

/// An existing imported mixed-ink stop carries its composite display color as well as the inks.
/// A replacement with that exact color and ink identity keeps it when only placement or opacity
/// changed. A changed tint of the same spot and process inks uses the document's print equivalent.
fn preserve_mixed_stop_colors(doc: &Document, new: &mut Gradient, old: &Gradient, params: &Value) {
    let previous: HashSet<_> = old.stops.iter().filter_map(|stop| mixed_stop_key(stop, &stop.color, stop.tint * 100.0)).collect();
    if previous.is_empty() {
        return;
    }
    let old_inks: HashSet<_> = previous.iter().map(|(inks, _, _)| *inks).collect();
    let old_names: HashSet<_> = old_inks.iter().map(|(name, _)| *name).collect();
    let old_tints: HashSet<_> = previous.iter().map(|(inks, tint, _)| (*inks, *tint)).collect();
    let old_colors: HashSet<_> = previous.iter().map(|(inks, _, color)| (*inks, *color)).collect();
    let Some(stops) = params.pointer("/gradient/stops").and_then(Value::as_array) else { return };
    // As `parse_stops` does, order the already validated input by its normalized offset, keeping
    // the order of coincident stops. A stop with no explicit color is intentionally resolved normally.
    let Some(mut input) = stops.iter().map(|stop| Some((stop.get("offset")?.as_f64()?.clamp(0.0, 1.0) as f32, stop))).collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if input.len() != new.stops.len() {
        return;
    }
    input.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Reserve unchanged stops at their old offsets first, then match relocated stops by their
    // remaining occurrences. Only an explicitly identified source can be reused for a copy.
    let mut occurrences = HashMap::new();
    let mut positions = HashMap::new();
    for stop in &old.stops {
        if let Some(key) = mixed_stop_key(stop, &stop.color, stop.tint * 100.0) {
            *occurrences.entry(key).or_insert(0usize) += 1;
            *positions.entry((key, stop.offset.to_bits())).or_insert(0usize) += 1;
        }
    }
    let supplied = new
        .stops
        .iter()
        .zip(input)
        .map(|(stop, (offset, provided))| {
            // The app serializes a stop's tint as f32 percent (stops_json). Reading and reserializing
            // that percent during link resolution can move the stored fraction by one ULP. Match the
            // supplied percent against the original serialization, not the newly rounded fraction.
            let tint_percent = provided.get("tint").and_then(Value::as_f64).map_or(stop.tint * 100.0, |tint| tint.clamp(0.0, 100.0) as f32);
            let color = provided.get("color").and_then(color_value)?;
            let supplied_key = mixed_stop_key(stop, &color, tint_percent).filter(|_| stop.offset == offset)?;
            // Use the original ramp's ink-name reference. The replacement stops must be
            // available for mutation after this matching pass.
            let (name, plates) = supplied_key.0;
            let key = ((*old_names.get::<str>(name)?, plates), supplied_key.1, supplied_key.2);
            let source_stop = provided
                .get("sourceStop")
                .and_then(Value::as_u64)
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| old.stops.get(index));
            let source = source_stop.and_then(|source| mixed_stop_key(source, &source.color, source.tint * 100.0));
            // An invalid index has no source identity and follows ordinary matching.
            Some((key, color, source_stop.is_some(), source == Some(key)))
        })
        .collect::<Vec<_>>();
    let mut preserved = vec![false; supplied.len()];
    for (i, (stop, value)) in new.stops.iter().zip(&supplied).enumerate() {
        if let Some((key, _, sourced, explicit_source)) = value
            && (!*sourced || *explicit_source)
            && let Some(count) = positions.get_mut(&(*key, stop.offset.to_bits()))
            && *count > 0
            && let Some(remaining) = occurrences.get_mut(key)
        {
            *count -= 1;
            *remaining -= 1;
            preserved[i] = true;
        }
    }
    let profiles = vectorcraft_color::cms::active();
    for (i, (stop, value)) in new.stops.iter_mut().zip(supplied).enumerate() {
        let Some((key, color, sourced, explicit_source)) = value else { continue };
        let relocated = !preserved[i]
            && !sourced
            && occurrences.get_mut(&key).is_some_and(|count| {
                if *count == 0 {
                    return false;
                }
                *count -= 1;
                true
            });
        if preserved[i] || relocated || explicit_source {
            stop.color = color;
        } else if old_inks.contains(&key.0)
            && let Some(plates) = stop.plates
            && let Some(composite) = vectorcraft_doc::inks::mixed_stop_color(doc, &profiles, key.0.0, stop.tint, plates, profiles.settings().intent)
        {
            // If another stop already used the new tint, a genuine tint edit can still send the
            // calculated composite. A small channel tolerance accounts only for tint percent rounding.
            let same_composite = color.model() == vectorcraft_color::cms::Model::Cmyk
                && color.to_cmyk().into_iter().zip(composite.to_cmyk()).all(|(a, b)| (a - b).abs() <= 1.0e-6);
            if !old_tints.contains(&(key.0, key.1)) || old_colors.contains(&(key.0, key.2)) || same_composite {
                stop.color = composite;
            }
        }
    }
}

/// The paint `swatch.edit {paint, anyKind: true}` puts in the swatch `sw` in place of its own: a
/// gradient or pattern for a swatch of another kind, a color linked to another global or spot
/// swatch, or any paint for a tint swatch. `None` when `paint` is of the swatch's own kind.
fn other_kind(s: &Session, p: &Value, sw: &Swatch, cmd: &str) -> Result<Option<Paint>> {
    let Some(source) = p.get("paint").filter(|v| !v.is_null()) else { return Ok(None) };
    let paint = swatch_paint(s, p, source, cmd)?
        .filter(|paint| !paint.is_none())
        .ok_or_else(|| bad(cmd, "`paint` must give a color, swatch, gradient or pattern"))?;
    match (&paint, &sw.paint) {
        (Paint::Solid { swatch: Some(base), .. }, _) if *base == sw.name => Err(bad(cmd, format!("`{}` can't be a tint of itself", sw.name))),
        (Paint::Solid { swatch: Some(_), .. }, _) => Ok(Some(paint)),
        (Paint::Solid { .. }, Paint::Solid { swatch: None, .. })
        | (Paint::Gradient(_), Paint::Gradient(_))
        | (Paint::Pattern { .. }, Paint::Pattern { .. }) => Ok(None),
        (Paint::Solid { .. }, _) => Ok(Some(paint)),
        _ if s.doc()?.doc.swatch_group_of(&sw.name).is_some() => {
            Err(bad(cmd, format!("`{}` is in a color group, which holds solid colors only", sw.name)))
        }
        _ => Ok(Some(stored_paint(paint, source))),
    }
}

fn swatch_edit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.edit";
    let name = optional_swatch_text(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?.to_string();
    let d = &s.doc()?.doc;
    let sw = d.swatch(&name).cloned().ok_or_else(|| bad(C, format!("no swatch `{name}`")))?;
    if sw.is_reserved() {
        return Err(bad(C, format!("`{name}` can't be edited")));
    }
    check_switches(p, &["spot", "global"], C)?;
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    if given("patternMatrix") {
        return Err(bad(C, "a swatch keeps no placement: give `patternMatrix` to paint.setFill or paint.setStroke"));
    }
    let any_kind = switch_or(p, "anyKind", false, C)?;
    if any_kind && (!given("paint") || ["mode", "global", "spot"].iter().any(|k| given(k))) {
        return Err(bad(C, "`anyKind` goes with `paint`, and without mode, global and spot"));
    }
    let solid = sw.paint.color();
    if solid.is_none() && (given("color") || given("mode") || bool_or(p, "spot", false)) {
        return Err(bad(C, "colour, mode and spot apply to solid-colour swatches only"));
    }
    if let Some((base, _)) = sw.tint_of()
        && !any_kind
        && ["color", "mode", "paint", "global", "spot"].iter().any(|k| given(k))
    {
        return Err(bad(C, format!("`{name}` is a tint of `{base}`: edit `{base}` (a tint swatch only takes a new name)")));
    }
    check_paint_alone(p, C)?;
    super::paint::check_keep_model(p, C)?;
    if let Some(v) = p.get("paint") {
        super::paint::check_keep_model(v, C)?;
        if super::paint::tint_param(v, C)?.is_some() && !super::paint::names_swatch(v) {
            return Err(bad(C, "`tint` needs a global or spot colour"));
        }
    }
    let replaced = if any_kind { other_kind(s, p, &sw, C)? } else { None };
    // A replacement paint of the swatch's kind (a dropped colour or edited gradient).
    let paint = match p.get("paint").filter(|v| !v.is_null() && replaced.is_none()) {
        Some(v) => match (swatch_paint(s, p, v, C)?, &sw.paint) {
            (Some(Paint::Solid { color, .. }), Paint::Solid { .. }) => {
                // The swatch's own color keeps its model, as it does in `color` below.
                let own = solid.filter(|own| !super::paint::names_swatch(v) && v.get("color").and_then(color_value) == Some(*own));
                Some(Paint::solid(own.unwrap_or(color)))
            }
            // Stored as `swatch.new` stores it.
            (Some(Paint::Gradient(mut new)), Paint::Gradient(old)) => {
                preserve_mixed_stop_colors(d, &mut new.gradient, &old.gradient, v);
                Some(stored_paint(Paint::Gradient(new), v))
            }
            (Some(new @ Paint::Pattern { .. }), Paint::Pattern { .. }) => Some(stored_paint(new, v)),
            _ => return Err(bad(C, format!("`{name}` takes a paint of its own kind (colour, gradient or pattern)"))),
        },
        None => None,
    };
    let mut color = match p.get("color").filter(|v| !v.is_null()) {
        Some(v) => {
            let c = color_value(v).ok_or_else(|| bad(C, format!("bad color {v}")))?;
            // The swatch's own color, and a color given with a mode, keep their model.
            Some(if given("mode") || solid == Some(c) { c } else { super::paint::new_color(s, p, c) })
        }
        None => paint.as_ref().and_then(Paint::color).or(solid),
    };
    if let (Some(c), Some(m)) = (color, optional_swatch_text(p, "mode", C)?) {
        color = Some(convert_to_mode(s, c, m, C)?);
    }
    let own_kind = replaced.is_none();
    let color = color.filter(|_| own_kind);
    let spot = own_kind && bool_or(p, "spot", sw.spot);
    let global = spot || (own_kind && bool_or(p, "global", sw.global));
    let to = name_param(p, "newName", C)?.filter(|n| *n != name).map_or_else(|| name.clone(), |n| d.free_swatch_name(&n));
    let shown = color.filter(|_| global).and_then(|c| {
        let mut ink = d.own_ink(&Swatch { name: name.clone(), paint: Paint::solid(c), global, spot })?;
        ink.tints = ink.tints.filter(|_| Some(c) == solid);
        Some(ink)
    });
    let mixes = shown
        .zip(color)
        .map_or(MixedStops::Keep, |(ink, c)| MixedStops::of(&sw, &Swatch { name: to.clone(), paint: Paint::solid(c), global, spot }, ink));
    let relink = Relink { from: name.clone(), to: to.clone(), color: shown, mixes, keep: global };
    // Swatch Options with nothing changed records no undo step. Linked art that shows another color than the swatch gives
    // it, as after a change of the color settings, still takes that color.
    let same_paint = own_kind && if solid.is_some() { color == solid } else { paint.as_ref().is_none_or(|new| *new == sw.paint) };
    if to == name && spot == sw.spot && global == sw.global && same_paint && !relink.changes(s)? {
        return Ok(json!({"name": to, "relinked": 0}));
    }
    let RasterPlateRename { keys: renamed_keys, blobs: renamed_blobs } = plan_raster_plate_rename(d, &name, &to, C)?;
    // Paints given the gradient of a gradient swatch follow its name, and are unlinked when it
    // takes a paint of another kind.
    let ramp_moved = (!own_kind || to != name) && matches!(sw.paint, Paint::Gradient(_));
    let ramp_link = own_kind.then_some(to.as_str());
    let colorized_ok = super::paint::check_colorized(d).is_ok();
    let keep_source = spot && same_paint;
    let clear_sources = sw.spot && !keep_source;
    let relinked = s.edit_swatch_rename("Swatch Options", &name, &to, |d, _| {
        let w = d.swatch_mut(&name).ok_or_else(|| bad(C, format!("no swatch `{name}`")))?;
        w.name = to.clone();
        w.spot = spot;
        w.global = global;
        match (color, &mut w.paint) {
            (Some(c), Paint::Solid { color: wc, .. }) => *wc = c,
            (_, wp) => {
                if let Some(new) = replaced.or(paint) {
                    *wp = new;
                }
            }
        }
        edit_tint_source(d, &name, &to, keep_source, clear_sources);
        let mut relinked = map_swatch_paints(d, &mut |p| relink_paint(p, std::slice::from_ref(&relink)));
        if ramp_moved {
            relinked += relink_ramps(d, &|n| n == name, ramp_link);
        }
        if !renamed_keys.is_empty() {
            d.images.extend(renamed_blobs);
            super::links::editing_brush_art(d, |d| {
                d.update_images(
                    |image| image.link.is_none() && renamed_keys.contains_key(&image.key),
                    |image| image.key.clone_from(&renamed_keys[&image.key]),
                );
            });
            let mut shared_with_placed = HashSet::new();
            d.visit_placed(|_, placed| {
                if renamed_keys.contains_key(&placed.key) {
                    shared_with_placed.insert(placed.key.clone());
                }
            });
            for key in renamed_keys.into_keys() {
                if !shared_with_placed.contains(&key) {
                    d.images.remove(&key);
                }
            }
        }
        // A fold line role carried by the swatch follows its new name, as the strokes do.
        super::addons::role_swatch_edited(d, &name, &to, global);
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(C, e))?;
        Ok(relinked)
    })?;
    relink.defaults(s, clear_sources)?;
    if ramp_moved {
        map_default_paints_by(s, &mut |p| relink_ramp(p, &|n| n == name, ramp_link))?;
    }
    Ok(json!({"name": to, "relinked": relinked}))
}

/// Move a retained tint source with its swatch, or clear it and the linked stops' sources.
fn edit_tint_source(d: &mut Document, from: &str, to: &str, keep: bool, clear_stops: bool) {
    if !keep {
        d.tint_sources.remove(from);
    } else if from != to
        && let Some(source) = d.tint_sources.remove(from)
    {
        d.tint_sources.insert(to.to_string(), source);
    }
    if clear_stops {
        map_all_paints(d, &mut |p| {
            let Paint::Gradient(g) = p else { return None };
            let mut p = g.gradient.stops.iter().any(|stop| has_stop_source(stop, from)).then(|| p.clone())?;
            clear_stop_sources(&mut p, from);
            Some(p)
        });
    }
}

fn has_stop_source(stop: &GradientStop, name: &str) -> bool {
    stop.swatch.as_deref() == Some(name) && stop.tints.is_some()
}

/// Clear the tint sources of gradient stops linked to `name`.
fn clear_stop_sources(p: &mut Paint, name: &str) -> bool {
    let Paint::Gradient(g) = p else { return false };
    g.gradient.stops.iter_mut().fold(false, |changed, stop| {
        let cleared = has_stop_source(stop, name) && stop.tints.take().is_some();
        changed | cleared
    })
}

pub(super) fn swatch_json(sw: &Swatch, group: Option<&str>) -> Value {
    let mut v = json!({"name": sw.name, "group": group, "global": sw.global, "spot": sw.spot});
    match &sw.paint {
        Paint::None => v["kind"] = json!("none"),
        Paint::Solid { color, swatch, tint } => {
            v["kind"] = json!("color");
            v["color"] = json!(color);
            v["hex"] = json!(color.to_hex());
            if let Some(base) = swatch {
                v["tintOf"] = json!(base);
                v["tint"] = json!(tint_percent(*tint));
            }
        }
        Paint::Gradient(g) => {
            v["kind"] = json!("gradient");
            v["gradient"] = json!(g.gradient.kind.label().to_lowercase());
        }
        Paint::Pattern { pattern, .. } => {
            v["kind"] = json!("pattern");
            v["pattern"] = json!(pattern);
        }
    }
    v
}

fn swatch_list(s: &mut Session, p: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let only = optional_swatch_text(p, "group", "swatch.list")?;
    let groups: Vec<&SwatchGroup> = match only {
        Some(g) => vec![d.swatch_groups.iter().find(|x| x.name == g).ok_or_else(|| bad("swatch.list", format!("no colour group `{g}`")))?],
        None => d.swatch_groups.iter().collect(),
    };
    let swatches: Vec<Value> = listed_swatches(d, only.is_none(), groups.clone()).map(|(w, g)| swatch_json(w, g)).collect();
    let groups: Vec<Value> =
        groups.iter().map(|g| json!({"name": g.name, "swatches": g.swatches.iter().map(|w| &w.name).collect::<Vec<_>>()})).collect();
    Ok(json!({"swatches": swatches, "groups": groups}))
}

/// The swatches `swatch.list` lists, in its order, each with the name of the colour group it is
/// in: with `ungrouped`, the swatches outside groups (the built-in Registration swatch after None,
/// as the panel shows it), then those of `groups`.
pub(super) fn listed_swatches<'a>(
    d: &'a Document,
    ungrouped: bool,
    groups: Vec<&'a SwatchGroup>,
) -> impl Iterator<Item = (&'a Swatch, Option<&'a str>)> + 'a {
    let none = d.swatches.iter().take_while(|w| w.paint.is_none()).count();
    let (specials, rest) = d.swatches.split_at(none);
    let all = specials.iter().chain([vectorcraft_color::swatch::registration()]).chain(rest);
    let ungrouped = all.filter(move |_| ungrouped).map(|w| (w, None));
    let grouped = groups.into_iter().flat_map(|g| g.swatches.iter().map(move |w| (w, Some(g.name.as_str()))));
    ungrouped.chain(grouped)
}

fn swatch_sort(s: &mut Session, _: &Value) -> Result<Value> {
    s.edit("Sort Swatches", |d, _| {
        // [None] and other bracketed specials stay first, like the reference app.
        let key = |sw: &Swatch| (!sw.name.starts_with('['), sw.name.to_lowercase());
        d.swatches.sort_by_key(key);
        for g in &mut d.swatch_groups {
            g.swatches.sort_by_key(key);
        }
        Ok(())
    })?;
    ok()
}

/// The colors of the art `ids` that no swatch links them to and no solid swatch has, each once, in
/// paint order: the swatches Add Used Colors makes.
fn new_used_colors(d: &Document, ids: &[NodeId]) -> Vec<Color> {
    let (mut linked_to, mut colors) = (vec![], vec![]);
    artwork_colors(d, ids, false, &mut linked_to, &mut colors);
    // Colors a solid swatch already has are skipped.
    let have: HashSet<ColorKey> = d.swatches_iter().filter_map(|w| w.paint.color()).filter_map(|c| color_key(&c)).collect();
    colors.retain(|c| color_key(c).is_none_or(|k| !have.contains(&k)));
    colors
}

fn swatch_add_used(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.addUsedColors";
    let global = switch_or(p, "global", false, C)?;
    let only_selection = switch_or(p, "selection", false, C)?;
    let used_ids = |d: &Document, sel: &Selection| -> Result<Vec<NodeId>> {
        let ids: Vec<NodeId> = if only_selection { sel.objects.clone() } else { d.layers.iter().map(|l| l.id).collect() };
        if only_selection && ids.is_empty() {
            return Err(bad(C, "select artwork to add its colours"));
        }
        Ok(ids)
    };
    // Typing in progress is its own undo step and is in the document the colors are read from.
    super::variablecmds::settle_typing(s)?;
    // With no new color there is nothing to add or link, so no edit and no undo step.
    let st = s.doc()?;
    if new_used_colors(&st.doc, &used_ids(&st.doc, &st.selection)?).is_empty() {
        return Ok(json!({"added": [], "linked": 0}));
    }
    // Linking a paint to its new swatch keeps its color, so Global Edit gives the link to no other
    // member: a member whose color differs keeps it.
    let global_edit = s.doc_mut()?.global_edit.take();
    let edited = s.edit("Add Used Colors", |d, sel| {
        let ids = used_ids(&*d, &*sel)?;
        let colors = new_used_colors(d, &ids);
        let mut free = d.free_swatch_names();
        let mut links = vec![];
        for c in colors {
            let name = free.take(&color_name(c));
            d.swatches.push(Swatch { name: name.clone(), paint: Paint::solid(c), global, spot: false });
            links.push((c, name));
        }
        let linked = if global { link_colors(d, &ids, &links) } else { 0 };
        Ok((links.into_iter().map(|(_, n)| n).collect::<Vec<_>>(), linked))
    });
    s.doc_mut()?.global_edit = global_edit;
    let (added, linked) = edited?;
    Ok(json!({"added": added, "linked": linked}))
}

fn swatch_unused(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let names: Vec<&str> = d.swatches_iter().zip(unused_swatches(d)).filter(|(_, unused)| *unused).map(|(w, _)| w.name.as_str()).collect();
    Ok(json!({ "names": names }))
}

/// Delete the swatches nothing uses, as [`swatch_unused`] lists them; a color group they leave empty
/// stays. Paints that still link to a deleted global swatch keep their color, unlinked. Returns how
/// many swatches went and the names of the global ones, whose links in the default paints the caller
/// drops ([`unlink_default_paints`]).
pub(super) fn delete_unused_swatches(d: &mut Document) -> Result<(usize, HashSet<String>)> {
    let doomed: Vec<bool> = d.swatches_iter().zip(unused_swatches(d)).map(|(w, unused)| unused && !w.is_reserved()).collect();
    let count = doomed.iter().filter(|gone| **gone).count();
    if count == 0 {
        return Ok((0, HashSet::new()));
    }
    let mut global: HashSet<String> = d.swatches_iter().zip(&doomed).filter(|(w, gone)| **gone && w.global).map(|(w, _)| w.name.clone()).collect();
    let colorized_ok = super::paint::check_colorized(d).is_ok();
    // By place, not by name: a swatch in use, or a color group, may have the name of an unused one.
    let mut doomed = doomed.into_iter();
    let mut keep = |_: &Swatch| !doomed.next().unwrap_or(false);
    d.swatches.retain(&mut keep);
    if !d.swatch_groups.is_empty() {
        d.swatch_groups.iter_mut().for_each(|g| g.swatches.retain(&mut keep));
    }
    drop_tint_sources(d);
    d.swatches_iter().for_each(|w| {
        global.remove(&w.name);
    });
    if !global.is_empty() {
        map_swatch_links(d, &mut |_, link, _| unlink(&global, link));
        super::paint::check_colorized_kept(colorized_ok, d).map_err(EngineError::Other)?;
    }
    Ok((count, global))
}

/// Drop the links to the swatches `names` from the fill and stroke new art takes.
pub(super) fn unlink_default_paints(s: &mut Session, names: &HashSet<String>) -> Result<()> {
    map_default_paints(s, &mut |_, link, _| unlink(names, link))
}

/// Take away `link` when it names one of `names` → whether it did.
fn unlink(names: &HashSet<String>, link: &mut Option<String>) -> bool {
    link.as_ref().is_some_and(|l| names.contains(l)) && link.take().is_some()
}

/// Whether nothing uses each swatch, in [`Document::swatches_iter`]'s order ([`swatch_unused`]).
fn unused_swatches(d: &Document) -> Vec<bool> {
    let by_name = swatches_by_name(d);
    // Links with their tints, so a tint swatch is used where its tint of its base is.
    let (mut links, mut colors, mut gradients, mut patterns, mut gradient_links) = (vec![], vec![], vec![], vec![], vec![]);
    let mut color = |c: &Color, link: Option<&String>, tint: f32| match link {
        Some(l) if by_name.contains_key(l.as_str()) => links.push((l.clone(), tint)),
        _ => colors.push(*c),
    };
    let mut paint = |p: &Paint| match p {
        Paint::Solid { color: c, swatch, tint } => color(c, swatch.as_ref(), *tint),
        Paint::Gradient(g) => {
            g.gradient.stops.iter().for_each(|s| color(&s.color, s.swatch.as_ref(), s.tint));
            gradient_links.extend(g.swatch.clone());
            gradients.push(g.gradient.clone());
        }
        Paint::Pattern { pattern, .. } => patterns.push(pattern.clone()),
        Paint::None => {}
    };
    d.visit_paints(&mut paint);
    // The art of a brush is drawn where a stroke paints with the brush.
    let lib = vectorcraft_brush::library(d);
    let brush_art = super::brushsym::used_brush_art(d, &lib);
    brush_art.iter().for_each(|n| visit_node_paints(n, &mut paint));
    let trees = d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(d.graph_designs.iter().map(|g| &g.art));
    let trees: Vec<&vectorcraft_doc::Node> = trees.chain(d.patterns.iter().flat_map(|p| &p.art)).map(|n| &**n).chain(brush_art).collect();
    // An effect can name swatches in its settings, as Duotone's tones do.
    let mut effect_texts: HashSet<&str> = HashSet::new();
    // The document's fold line roles name the swatches that their next lines are painted with.
    let role_swatches: HashSet<&str> = super::addons::stored_role_swatches(d).collect();
    d.graphic_styles.iter().for_each(|g| effect_setting_texts(&g.appearance, &mut effect_texts));
    // A piece of a Shaper group that is hidden now takes its look again when it reappears.
    for &root in &trees {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            effect_setting_texts(&n.appearance, &mut effect_texts);
            if let vectorcraft_doc::NodeKind::Text(t) = &n.kind
                && let Some(type_path) = &t.type_path_paint
            {
                effect_setting_texts(type_path, &mut effect_texts);
            }
            let Some(spec) = n.extras().shaper.as_ref() else { return };
            spec.piece_looks().into_iter().for_each(|look| effect_setting_texts(look, &mut effect_texts));
            // A face draws the fills of its look, and an edge the strokes.
            let faces = spec.faces.iter().filter(|f| !f.erase).filter_map(|f| f.paint.as_ref());
            for item in faces.flat_map(|look| &look.items) {
                if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
                    paint(&f.paint);
                }
            }
            for item in spec.edge_looks().into_iter().flat_map(|look| &look.items) {
                if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
                    paint(&s.paint);
                }
            }
        });
    }
    // The fill and stroke a style gives characters use their swatches even while no text uses the
    // style.
    for attrs in d.char_styles.iter().map(|def| &def.attrs).chain(d.para_styles.iter().map(|def| &def.char_attrs)) {
        for key in ["fill", "stroke"] {
            if let Some(p) = attrs.get(key).and_then(|v| serde_json::from_value::<Paint>(v.clone()).ok()) {
                paint(&p);
            }
        }
    }
    let gradient_links: HashSet<&String> = gradient_links.iter().collect();
    let link_names: HashSet<&str> = links.iter().map(|(l, _)| l.as_str()).collect();
    let link_tints: HashSet<(&str, u32)> = links.iter().filter_map(|(l, t)| Some((l.as_str(), float_key(*t)?))).collect();
    let colors: HashSet<ColorKey> = colors.iter().filter_map(color_key).collect();
    let patterns: HashSet<&String> = patterns.iter().collect();
    let gradients: HashSet<GradientKey> = gradients.iter().filter_map(gradient_key).collect();
    // The spot inks the images placed from DCS files have plates for: their swatches print them.
    // Only images the art shows count: a deleted one's pixels stay for undo.
    let mut shown: HashSet<&str> = HashSet::new();
    // A linked image showing its preview, as while its file is missing, can have a plate of any spot ink.
    let mut plates_unknown = false;
    for root in trees {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                shown.insert(im.key.as_str());
                plates_unknown |= im.link.is_some() && d.images.get(&im.key).is_some_and(vectorcraft_doc::ImageBlob::is_proxy);
            }
        });
    }
    let plate_inks: HashSet<String> =
        shown.iter().filter_map(|k| d.images.get(*k)).flat_map(vectorcraft_doc::ImageBlob::spot_plates).map(|(name, _)| name).collect();
    let used = |w: &Swatch| {
        gradient_links.contains(&w.name)
            || effect_texts.contains(w.name.as_str())
            || role_swatches.contains(w.name.as_str())
            || (w.spot && plates_unknown)
            // A spot swatch prints the plate; a process one gives the color it prints as process.
            || (w.paint.color().is_some() && plate_inks.contains(&w.name))
            || match w.tint_of() {
                Some((base, tint)) => float_key(tint).is_some_and(|t| link_tints.contains(&(base, t))),
                None => link_names.contains(w.name.as_str()),
            }
            || match &w.paint {
                Paint::None => true,
                Paint::Solid { color, .. } => color_key(color).is_some_and(|k| colors.contains(&k)),
                Paint::Gradient(g) => gradient_key(&g.gradient).is_some_and(|k| gradients.contains(&k)),
                Paint::Pattern { pattern, .. } => patterns.contains(pattern),
            }
    };
    let used: Vec<bool> = d.swatches_iter().map(used).collect();
    // A swatch in use also uses the swatches it links to: a tint swatch its base, and a gradient
    // swatch those of its stops.
    let mut linked: HashSet<&str> = HashSet::new();
    for w in d.swatches_iter().zip(&used).filter_map(|(w, used)| used.then_some(w)) {
        linked.extend(w.tint_of().map(|(base, _)| base));
        if let Paint::Gradient(g) = &w.paint {
            linked.extend(g.gradient.stops.iter().filter_map(|s| s.swatch.as_deref()));
        }
    }
    d.swatches_iter().zip(used).map(|(w, used)| !used && !linked.contains(w.name.as_str())).collect()
}

/// The texts in the settings of `ap`'s effects (its own and those of its fills and strokes).
fn effect_setting_texts<'a>(ap: &'a vectorcraft_doc::Appearance, out: &mut HashSet<&'a str>) {
    let rows = ap.items.iter().flat_map(|it| it.effects());
    let mut todo: Vec<&Value> = ap.effects.iter().chain(rows).map(|e| &e.params).collect();
    while let Some(v) = todo.pop() {
        match v {
            Value::String(text) => {
                out.insert(text);
            }
            Value::Array(items) => todo.extend(items),
            Value::Object(fields) => todo.extend(fields.values()),
            _ => {}
        }
    }
}

fn swatch_make_gradient(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.makeGradient";
    let mut seen: HashSet<String> = HashSet::new();
    let names: Vec<String> = checked_swatch_names(p, "names", C)?.into_iter().filter(|n| seen.insert(n.clone())).collect();
    if names.len() < 2 {
        return Err(bad(C, "give two or more solid-colour swatches"));
    }
    let requested = name_param(p, "name", C)?;
    let d = &s.doc()?.doc;
    let by_name = swatches_by_name(d);
    let mut stops = Vec::with_capacity(names.len());
    let last = (names.len() - 1) as f32;
    for (i, n) in names.iter().enumerate() {
        let sw = by_name.get(n.as_str()).ok_or_else(|| bad(C, format!("no swatch `{n}`")))?;
        if sw.is_reserved() {
            return Err(bad(C, format!("`{n}` can't be used in a gradient")));
        }
        let solid = super::paint::swatch_solid(d, n, None).map_err(|_| bad(C, format!("`{n}` isn't a solid colour")))?;
        let offset = (i as f32 / last).clamp(0.0, 1.0);
        let stop = match solid {
            Paint::Solid { color, swatch, tint } => {
                GradientStop { offset, color, opacity: 1.0, midpoint: 0.5, swatch, tint, plates: None, tints: None }
            }
            _ => return Err(bad(C, format!("`{n}` isn't a solid colour"))),
        };
        stops.push(stop);
    }
    let count = stops.len();
    let mut gradient = Gradient::new(GradientKind::Linear, stops);
    d.source_stops(&mut gradient);
    let paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(gradient)));
    let name = s.edit("Make Gradient", |d, _| {
        let name = match &requested {
            Some(req) => d.free_swatch_name(req),
            None => d.new_swatch_name(&paint),
        };
        d.swatches.push(Swatch { name: name.clone(), paint, global: false, spot: false });
        Ok(name)
    })?;
    Ok(json!({ "name": name, "stops": count }))
}

fn swatch_merge(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.merge";
    let names = names_param(p, C)?;
    let d = &s.doc()?.doc;
    let by_name = swatches_by_name(d);
    for n in &names {
        let sw = by_name.get(n.as_str()).ok_or_else(|| bad(C, format!("no swatch `{n}`")))?;
        if sw.is_reserved() {
            return Err(bad(C, format!("`{n}` can't be merged")));
        }
        if sw.paint.color().is_none() {
            return Err(bad(C, format!("`{n}` isn't a solid colour")));
        }
    }
    let (keep, merged) = names.split_first().ok_or_else(|| bad(C, "give two or more swatches"))?;
    if merged.is_empty() {
        return Err(bad(C, "give two or more swatches"));
    }
    let kept = d.swatch(keep).ok_or_else(|| bad(C, format!("no swatch `{keep}`")))?;
    let color = d.own_ink(kept).unwrap_or_else(|| d.linked_color(kept.paint.color().unwrap_or_default(), kept.spot).into());
    let link = kept.global.then(|| keep.clone());
    let merged_names: HashSet<&str> = merged.iter().map(String::as_str).collect();
    // Tints keep their tint (of the kept colour).
    let mut relink = |c: &mut Color, l: &mut Option<String>, t: &mut f32| {
        if !l.as_ref().is_some_and(|l| merged_names.contains(l.as_str())) {
            return false;
        }
        *c = color.tinted(*t);
        *l = link.clone();
        true
    };
    // A stop linked to a merged swatch loses its process plates, which printed with that ink, and the
    // source of that ink's tints.
    let mut unplate = |p: &Paint| {
        let mut q = p.clone();
        drop_stop_plates(&mut q, &merged_names).then_some(q)
    };
    let mut source = |p: &Paint| {
        let mut q = p.clone();
        source_linked_stops(&mut q, keep, color).then_some(q)
    };
    let colorized_ok = super::paint::check_colorized(d).is_ok();
    let relinked = s.edit("Merge Swatches", |d, _| {
        take_swatches(d, merged, |_| true);
        drop_tint_sources(d);
        map_all_paints(d, &mut unplate);
        let relinked = map_swatch_links(d, &mut relink);
        if color.tints.is_some() {
            map_all_paints(d, &mut source);
        }
        // The lines of a merged role swatch link to the kept swatch, which takes that role.
        super::addons::role_swatches_merged(d, merged, keep, link.is_some());
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(C, e))?;
        Ok(relinked)
    })?;
    s.record_swatch_replacements(merged)?;
    map_default_paints_by(s, &mut |p| {
        let unplated = drop_stop_plates(p, &merged_names);
        p.map_links(&mut relink) | unplated | source_linked_stops(p, keep, color)
    })?;
    s.script_style_trail.relinked = true;
    Ok(json!({"name": keep, "merged": merged, "relinked": relinked}))
}

/// Give `p`'s gradient stops linked to the swatch `name`, which shows `ink`, the source of its tints,
/// where they show a tint of it. True when a stop changed.
fn source_linked_stops(p: &mut Paint, name: &str, ink: InkColor) -> bool {
    let Paint::Gradient(g) = p else { return false };
    let mut changed = false;
    for st in g.gradient.stops.iter_mut().filter(|st| st.swatch.as_deref() == Some(name)) {
        let source = ink.source(st.tint).filter(|source| source.shown == st.color);
        changed |= st.tints != source;
        st.tints = source;
    }
    changed
}

/// Clear the process plates and the tint sources of `p`'s gradient stops linked to a swatch in
/// `names`. True when any stop had one.
fn drop_stop_plates(p: &mut Paint, names: &HashSet<&str>) -> bool {
    let Paint::Gradient(g) = p else { return false };
    g.gradient
        .stops
        .iter_mut()
        .filter(|st| st.swatch.as_deref().is_some_and(|l| names.contains(l)))
        .fold(false, |ch, st| st.plates.take().is_some() | st.tints.take().is_some() | ch)
}

fn swatch_ungroup(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.ungroup";
    let name = optional_swatch_text(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?.to_string();
    let moved = s.edit("Ungroup Color Group", |d, _| {
        let i = d.swatch_groups.iter().position(|g| g.name == name).ok_or_else(|| bad(C, format!("no colour group `{name}`")))?;
        let g = d.swatch_groups.remove(i);
        let names: Vec<String> = g.swatches.iter().map(|w| w.name.clone()).collect();
        d.swatches.extend(g.swatches);
        Ok(names)
    })?;
    Ok(json!({ "swatches": moved }))
}

fn swatch_rename_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.renameGroup";
    let group = text_param(p, "group", C)?.ok_or_else(|| bad(C, "missing `group`"))?.to_string();
    let name = text_param(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?.trim().to_string();
    if name.is_empty() {
        return Err(bad(C, "`name` is empty"));
    }
    let d = &s.doc()?.doc;
    if !d.swatch_groups.iter().any(|g| g.name == group) {
        return Err(bad(C, format!("no colour group `{group}`")));
    }
    if name == group {
        return Ok(json!({ "name": name }));
    }
    if d.swatch_name_taken(&name) {
        return Err(bad(C, format!("a swatch or color group named `{name}` already exists")));
    }
    // A drag still in progress is a step of its own, so canceling or undoing it leaves the rename.
    if !s.previewing && s.batch_stash.is_none() && (s.in_interaction() || s.holds_interaction()) {
        super::settle_interaction(s)?;
    }
    s.edit("Color Group Options", |d, _| {
        let g = d.swatch_groups.iter_mut().find(|g| g.name == group).ok_or_else(|| bad(C, format!("no colour group `{group}`")))?;
        g.name.clone_from(&name);
        Ok(())
    })?;
    Ok(json!({ "name": name }))
}

fn swatch_sort_by_kind(s: &mut Session, _: &Value) -> Result<Value> {
    let rank = |w: &Swatch| match &w.paint {
        Paint::None => 0,
        Paint::Solid { .. } if !w.spot => 1,
        Paint::Solid { .. } => 2,
        Paint::Gradient(_) => 3,
        Paint::Pattern { .. } => 4,
    };
    s.edit("Sort Swatches", |d, _| {
        // A stable sort: swatches keep their order within a kind.
        d.swatches.sort_by_key(rank);
        for g in &mut d.swatch_groups {
            g.swatches.sort_by_key(rank);
        }
        Ok(())
    })?;
    ok()
}

fn swatch_spot_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.spotOptions";
    let was = s.doc()?.doc.spot_use_lab;
    let use_lab = match p.get("useLab").filter(|v| !v.is_null()) {
        Some(v) => v.as_bool().ok_or_else(|| bad(C, "`useLab` must be true or false"))?,
        None => was,
    };
    if use_lab == was {
        return Ok(json!({"useLab": use_lab, "relinked": 0}));
    }
    let (relinked, bases) = s.edit("Spot Colors", |d, _| {
        d.spot_use_lab = use_lab;
        // Each Lab spot swatch with the colour its linked paints now show.
        let bases: Vec<(String, Color)> = d
            .swatches_iter()
            .filter(|w| w.spot && matches!(w.paint, Paint::Solid { color: Color::Lab { .. }, swatch: None, .. }))
            .filter_map(|w| Some((w.name.clone(), d.global_color(&w.name)?)))
            .collect();
        let relinked = map_swatch_paints(d, &mut |p| p.map_links_keeping_mixes(&mut follow_bases(&bases)));
        Ok((relinked, bases))
    })?;
    map_default_paints_by(s, &mut |p| p.map_links_keeping_mixes(&mut follow_bases(&bases)))?;
    Ok(json!({"useLab": use_lab, "relinked": relinked}))
}

/// Recolour the colours linked to the swatches of `bases` (name, colour) to that colour at their
/// tint; true when a colour changed.
fn follow_bases(bases: &[(String, Color)]) -> impl FnMut(&mut Color, &mut Option<String>, &mut f32) -> bool + '_ {
    |c, link, tint| {
        let Some((_, base)) = bases.iter().find(|(n, _)| link.as_ref() == Some(n)) else { return false };
        let new = base.tinted(*tint);
        std::mem::replace(c, new) != new
    }
}

/// A colour group rewrite: its name afterwards and the swatch links it changed.
pub(super) struct GroupEdit {
    name: String,
    swatches: Vec<String>,
    relinks: Vec<Relink>,
    /// The gradient swatches removed or turned into a color.
    ramps: HashSet<String>,
    removed: Vec<String>,
    relinked: usize,
}

impl GroupEdit {
    /// Apply link changes to new-art paints and record replacements only for a committed rewrite.
    pub(super) fn defaults(&self, s: &mut Session, committed: bool) -> Result<()> {
        if committed {
            s.record_swatch_replacements(&self.removed)?;
        }
        if !self.relinks.is_empty() {
            map_default_paints_by(s, &mut |p| relink_paint(p, &self.relinks))?;
        }
        if !self.ramps.is_empty() {
            map_default_paints_by(s, &mut |p| relink_ramp(p, &|n| self.ramps.contains(n), None))?;
        }
        Ok(())
    }

    /// How many paints linked to the group's swatches the rewrite changed.
    pub(super) fn relinked(&self) -> usize {
        self.relinked
    }
}

/// Whether each swatch of the color group at `gi` is the document's first of its name, the one a
/// link or a lookup finds. Several swatches can have one name in an opened file.
pub(super) fn firsts_of_names(d: &Document, gi: usize) -> Vec<bool> {
    let mut earlier: HashSet<&str> =
        d.swatches.iter().chain(d.swatch_groups.iter().take(gi).flat_map(|g| g.swatches.iter())).map(|w| w.name.as_str()).collect();
    d.swatch_groups.get(gi).into_iter().flat_map(|g| g.swatches.iter()).map(|w| earlier.insert(w.name.as_str())).collect()
}

/// Rewrite colour group `group` with `colors`: its swatches take them in order (keeping their
/// names, kinds and global or spot flags), a `None` removes the swatch at its place, extra colors
/// are added as new swatches and swatches past the end are removed. With `colors_only`, a swatch
/// that is not a color (a gradient, pattern or None swatch) keeps its place and paint and takes no
/// entry of `colors`, which go to the group's color swatches in order. Paints linked to its global
/// swatches follow (a removed swatch's are unlinked), except a tint swatch of the group: it shows
/// the color `colors` gives it, without its link when its base's new color would change it.
/// `rename` renames the group. A built-in swatch (None, Registration) it would change or remove is
/// refused.
pub(super) fn rewrite_group(
    d: &mut Document,
    group: &str,
    colors: &[Option<Color>],
    colors_only: bool,
    rename: Option<&str>,
    cmd: &str,
) -> Result<GroupEdit> {
    let gi = d.swatch_groups.iter().position(|g| g.name == group).ok_or_else(|| bad(cmd, format!("no colour group `{group}`")))?;
    let name = match rename.map(str::trim).filter(|n| !n.is_empty() && *n != group) {
        Some(n) => d.free_swatch_name(n),
        None => group.to_string(),
    };
    let old = &d.swatch_groups[gi].swatches;
    // The place in `colors` of each swatch's new color; none for a swatch kept as it is.
    let mut taken = 0;
    let places: Vec<Option<usize>> = old
        .iter()
        .map(|w| {
            (!colors_only || w.paint.color().is_some()).then(|| {
                taken += 1;
                taken - 1
            })
        })
        .collect();
    let new_color = |place: Option<usize>| place.and_then(|i| colors.get(i).copied().flatten());
    if let Some(w) = old
        .iter()
        .zip(&places)
        .find(|(w, place)| place.is_some() && w.is_reserved() && new_color(**place).is_none_or(|c| w.paint.color() != Some(c)))
        .map(|x| x.0)
    {
        return Err(bad(cmd, format!("`{}` can't be edited or removed", w.name)));
    }
    // Art linked to a name whose first swatch is elsewhere does not follow a later one here.
    let firsts = firsts_of_names(d, gi);
    let colorized_ok = super::paint::check_colorized(d).is_ok();
    let mut relinks = vec![];
    // The gradient swatches that are removed or take a color: paints given their gradient drop the name.
    let ramps: HashSet<String> = old
        .iter()
        .zip(&places)
        .zip(&firsts)
        .filter(|((w, place), first)| **first && place.is_some() && matches!(w.paint, Paint::Gradient(_)))
        .map(|((w, _), _)| w.name.clone())
        .collect();
    let old = std::mem::take(&mut d.swatch_groups[gi].swatches);
    // The swatches that stay, each with its new color (none for one kept as it is) and whether it is
    // the first of its name.
    let mut kept: Vec<(Swatch, Option<Color>, bool)> = vec![];
    let mut removed = vec![];
    for ((w, place), first) in old.into_iter().zip(places).zip(firsts) {
        match (place, new_color(place)) {
            (None, _) => kept.push((w, None, first)),
            (_, Some(c)) => kept.push((w, Some(c), first)),
            (_, None) if !first => {}
            (_, None) => {
                removed.push(w.name.clone());
                if w.global {
                    relinks.push(Relink { from: w.name.clone(), to: w.name, color: None, mixes: MixedStops::Keep, keep: false });
                }
            }
        }
    }
    // The colors that links to the changed swatches that are not global show, first of a name, where
    // no global swatch and none outside the group has it.
    let global: HashSet<String> = kept.iter().filter(|(w, ..)| w.global).map(|(w, ..)| w.name.clone()).collect();
    let mut plain: HashMap<String, Color> = HashMap::new();
    for (w, c, first) in &mut kept {
        if let Some(c) = *c
            && w.paint.color() != Some(c)
        {
            let was = w.clone();
            // A tint swatch becomes a colour of its own.
            w.paint = Paint::solid(c);
            // Art linked to a Lab spot shows it as the Spot Colors options say.
            let shown = d.linked_color(c, w.spot);
            if w.global && *first {
                d.tint_sources.remove(&w.name);
                let mixes = MixedStops::of(&was, w, shown.into());
                relinks.push(Relink { from: was.name, to: w.name.clone(), color: Some(shown.into()), mixes, keep: true });
            } else if !global.contains(&w.name) && d.swatch(&w.name).is_none() {
                plain.entry(w.name.clone()).or_insert(shown);
            }
        }
    }
    // A tint swatch given the color it has keeps it: it becomes a color of its own when its base
    // takes a color that would change it.
    for (w, c, _) in &mut kept {
        if let Some(c) = *c
            && let Some((base, tint)) = w.tint_of()
            && relinks
                .iter()
                .filter(|r| r.from == base)
                .filter_map(|r| r.color)
                .chain(plain.get(base).copied().map(InkColor::from))
                .any(|n| n.tinted(tint) != c)
        {
            w.paint = Paint::solid(c);
        }
    }
    let mut swatches: Vec<Swatch> = kept.into_iter().map(|(w, ..)| w).collect();
    let mut free = d.free_swatch_names();
    free.insert(&name);
    swatches.iter().for_each(|w| free.insert(&w.name));
    for c in colors.iter().skip(taken).flatten() {
        let nm = free.take(&color_name(*c));
        swatches.push(Swatch { name: nm, paint: Paint::solid(*c), global: false, spot: false });
    }
    let g = &mut d.swatch_groups[gi];
    (g.name, g.swatches) = (name.clone(), swatches);
    let names = g.swatches.iter().map(|w| w.name.clone()).collect();
    drop_tint_sources(d);
    let mut relinked = if relinks.is_empty() { 0 } else { map_swatch_paints(d, &mut |p| relink_paint(p, &relinks)) };
    if !ramps.is_empty() {
        relinked += relink_ramps(d, &|n| ramps.contains(n), None);
    }
    super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(cmd, e))?;
    Ok(GroupEdit { name, swatches: names, relinks, ramps, removed, relinked })
}

fn swatch_edit_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.editGroup";
    let group = optional_swatch_text(p, "group", C)?.ok_or_else(|| bad(C, "missing `group`"))?;
    // A null removes the swatch at that place.
    let entries = optional_swatch_list(p, "colors", C)?.ok_or_else(|| bad(C, "missing `colors`"))?;
    let colors: Vec<Option<Color>> = entries
        .iter()
        .map(|v| if v.is_null() { Ok(None) } else { color_value(v).map(Some).ok_or_else(|| bad(C, format!("bad colour {v}"))) })
        .collect::<Result<_>>()?;
    super::paint::check_keep_model(p, C)?;
    // A color its swatch already has keeps its model. The others take the document's. A color key
    // (`recolor.colors`) names a color rounded to its steps, so a key of the swatch's own color
    // gives the swatch that color, unrounded.
    let old: Vec<Option<Color>> =
        s.doc()?.doc.swatch_groups.iter().find(|g| g.name == group).map(|g| g.swatches.iter().map(|w| w.paint.color()).collect()).unwrap_or_default();
    let is_key = |i: usize| entries.get(i).and_then(Value::as_str).and_then(vectorcraft_color::recolor::ColorKey::parse);
    let mut colors: Vec<Option<Color>> = colors
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            c.map(|c| match old.get(i).copied().flatten() {
                Some(o) if o == c || is_key(i).is_some_and(|k| k == vectorcraft_color::recolor::ColorKey::of(&o)) => o,
                _ => super::paint::new_color(s, p, c),
            })
        })
        .collect();
    // A null past the group's swatches removes nothing.
    while colors.len() > old.len() && colors.last() == Some(&None) {
        colors.pop();
    }
    let rename = optional_swatch_text(p, "rename", C)?;
    // The group's own colors, in order, under its own name change nothing: no undo step.
    if let Some(g) = s.doc()?.doc.swatch_groups.iter().find(|g| g.name == group)
        && rename.map(str::trim).is_none_or(|n| n.is_empty() || n == group)
        && old.len() == colors.len()
        && old.iter().zip(&colors).all(|(o, c)| c.is_some() && o == c)
    {
        return Ok(json!({"name": group, "swatches": g.swatches.iter().map(|w| w.name.clone()).collect::<Vec<_>>(), "relinked": 0}));
    }
    let e = s.edit("Edit Color Group", |d, _| rewrite_group(d, group, &colors, false, rename, C))?;
    e.defaults(s, true)?;
    Ok(json!({"name": e.name, "swatches": e.swatches, "relinked": e.relinked}))
}
