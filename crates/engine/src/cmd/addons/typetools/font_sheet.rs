//! Create Font Sheet (`addon.type.fontSheet`; Object › Plug-ins › Type Tools › Create Font
//! Sheet…): sample text at one or more sizes in each font the font menus list (or in the fonts a
//! filter or a list names), each labeled with its font's name, flowed down columns on the active
//! artboard and on new artboards to its right when it fills, as one group made in one undo step.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind, TextObject, TextRun};
use vectorcraft_text::{FontDb, FontMatch};

use super::super::super::create::{new_type_para, new_type_style};
use super::super::super::fonts::font_unavailable;
use super::super::super::panelcmds::artboard_at;
use super::super::super::typecmd::refresh_bounds;
use super::super::super::{CommandSpec, bad, cmd, has_doc, switch_or};
use crate::{Result, Session};

/// The command.
pub const COMMAND: &str = "addon.type.fontSheet";
/// The sample text when none is given.
pub const DEFAULT_TEXT: &str = "The quick brown fox jumps over the lazy dog";
/// Most sample entries one sheet sets.
pub const MAX_FONTS: usize = 5000;
/// Most characters the sample text has.
pub const MAX_CHARS: usize = 1000;
/// Most distinct point sizes in a sheet.
const MAX_SIZES: usize = 8;
/// The largest size a label is set at; a smaller sample's label is set at the sample's size.
const LABEL_SIZE: f64 = 9.0;
/// The space between the artboards the sheet adds, as `artboard.new` leaves it.
const ARTBOARD_GAP: f64 = 20.0;
/// The page a document without artboards lays the sheet out on (US Letter).
const LETTER: Rect = Rect { x0: 0.0, y0: 0.0, x1: 612.0, y1: 792.0 };

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.type.fontSheet",
        "Create Font Sheet",
        ["Object", "Plug-ins", "Type Tools"],
        None,
        "{text?: one line of sample text of at most 1000 characters without line or paragraph breaks or other control characters (\"The quick brown fox jumps over the lazy dog\"), size?: pt 1..1296 (12), sizes?: [pt…] (1–8 distinct sizes, each 1..1296; replaces size. Each font is sampled at every size in the order given), filter?: text (only the families whose name contains it, in any case; empty: every family), families?: [family name…] (instead of filter: these families, in this order; each must be available and named once; the error for an unavailable family includes any font folder problems; an error with any filter, an empty one included), allStyles?: false (true: sample each style of each family; false: the family's Regular, else its closest style), labels?: true (each entry starts with a line naming its font and, when there are several sizes, its point size, at the sample's size up to 9 pt, in the document's normal type font), columns?: 1..50 (2), gap?: pt 0..1000 (12, between entries and between columns), margin?: pt 0..1000 (36, inside each page), newArtboards?: true (false: the pages after the first are laid out in the same places without artboards), artboard?: n (0-based; the artboard the first page is; default: the active one), activeArtboard?: n (the journal records that default here, for a replay; `artboard` goes ahead of it)} set the sample text in every family the font menus list (the bundled, added and installed fonts), as point type labeled with the font's name, every line aligned left (right-to-left samples too), flowed down the columns of the active artboard, or artboard `artboard` (inset by `margin`) and on to new artboards of the same size to the right of the rightmost artboard when it fills, as one group named Font Sheet in the current layer (else the topmost layer shown and unlocked), in one undo step; the group is selected. Each row is as tall as the tallest laid-out entry. A sample wider than its column runs on past it. A family whose font can't be loaded, or with allStyles a style that can't, or a composite font with a part setting the sample whose font or style can't, is left out, listed in `skipped` and named in `warning`. A font that lacks a glyph needed by the sample stays on the sheet, and its name is listed in `fallback` and named in `warning`. An error, with nothing changed, when no font matches, when there are more than 5000 entries, when no font loads, or when the margin, gap and columns leave no room for an entry → {id, count, skipped: [family, or family and style…], fallback: [family, or family and style…], artboards: [index…] (the artboards added), warning?}",
        has_doc,
        font_sheet
    )]
}

/// `key` of `p`: `default` when omitted, else a number in `range`.
fn number(p: &Value, key: &str, default: f64, range: std::ops::RangeInclusive<f64>) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && range.contains(n))
            .ok_or_else(|| bad(COMMAND, format!("`{key}` must be a number {}..{}", range.start(), range.end()))),
    }
}

fn sample_sizes(p: &Value) -> Result<Vec<f64>> {
    let Some(listed) = p.get("sizes").filter(|value| !value.is_null()) else {
        return Ok(vec![number(p, "size", 12.0, 1.0..=1296.0)?]);
    };
    let invalid = || bad(COMMAND, format!("`sizes` must contain 1..{MAX_SIZES} distinct point sizes from 1 to 1296"));
    let listed = listed.as_array().filter(|values| (1..=MAX_SIZES).contains(&values.len())).ok_or_else(invalid)?;
    let mut sizes = Vec::with_capacity(listed.len());
    for value in listed {
        let size = value.as_f64().filter(|n| (1.0..=1296.0).contains(n) && !sizes.contains(n)).ok_or_else(invalid)?;
        sizes.push(size);
    }
    Ok(sizes)
}

/// The sample text of `p`: one line, not empty, at most [`MAX_CHARS`] characters.
fn sample_text(p: &Value) -> Result<String> {
    let text = match p.get("text") {
        None | Some(Value::Null) => return Ok(DEFAULT_TEXT.into()),
        Some(Value::String(t)) => t.clone(),
        Some(_) => return Err(bad(COMMAND, "`text` must be a string")),
    };
    if text.trim().is_empty() {
        return Err(bad(COMMAND, "`text` must not be empty"));
    }
    // The line and paragraph separators break a line too.
    if text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(bad(COMMAND, "`text` must be one line, without line breaks or other control characters"));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(bad(COMMAND, format!("`text` must be at most {MAX_CHARS} characters")));
    }
    Ok(text)
}

/// The families the sheet sets, in order: those `families` names, else those the font menus of
/// `db` list whose name contains `filter`.
fn families(p: &Value, db: &FontDb) -> Result<Vec<String>> {
    let filter = match p.get("filter") {
        None | Some(Value::Null) => None,
        Some(Value::String(f)) => Some(f.trim().to_lowercase()).filter(|f| !f.is_empty()),
        Some(_) => return Err(bad(COMMAND, "`filter` must be a string")),
    };
    let listed = match p.get("families") {
        None | Some(Value::Null) => {
            let menu = db.menu_family_list();
            let wanted = |f: &&String| filter.as_ref().is_none_or(|w| f.to_lowercase().contains(w.as_str()));
            let found: Vec<String> = menu.iter().filter(wanted).cloned().collect();
            if found.is_empty() {
                return Err(bad(COMMAND, "no font family matches `filter`"));
            }
            return Ok(found);
        }
        Some(_) if p.get("filter").is_some_and(|f| !f.is_null()) => return Err(bad(COMMAND, "give `families` or `filter`, not both")),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad(COMMAND, "`families` must be a list of font family names")),
    };
    if listed.is_empty() {
        return Err(bad(COMMAND, "`families` must name at least one family"));
    }
    let mut out: Vec<String> = Vec::with_capacity(listed.len());
    for f in listed {
        let f = f.as_str().map(str::trim).filter(|f| !f.is_empty()).ok_or_else(|| bad(COMMAND, "`families` must be a list of font family names"))?;
        if !db.has_family(f) {
            return Err(font_unavailable(COMMAND, format!("font family `{f}` is not available")));
        }
        // The name as the font menus spell it, looked up as the database compares names.
        let name = match db.composite_font(f) {
            Some(c) => c.name.clone(),
            None => db.canonical(f, "").0,
        };
        if out.iter().any(|o| o.to_lowercase() == name.to_lowercase()) {
            return Err(bad(COMMAND, format!("`families` names `{name}` twice")));
        }
        out.push(name);
    }
    Ok(out)
}

/// The index of the artboard the view has active, else the one the document opened on, else the first.
fn active_artboard(st: &crate::DocState) -> usize {
    let index_of = |id: u32| st.doc.artboards.iter().position(|a| a.id == id);
    st.active_artboard.and_then(index_of).or_else(|| st.doc.opened_artboard.and_then(index_of)).unwrap_or(0)
}

fn font_sheet(s: &mut Session, p: &Value) -> Result<Value> {
    font_sheet_in(s, p, FontDb::global())
}

/// [`font_sheet`] over the fonts of `db`.
fn font_sheet_in(s: &mut Session, p: &Value, db: &FontDb) -> Result<Value> {
    const C: &str = COMMAND;
    let text = sample_text(p)?;
    let sizes = sample_sizes(p)?;
    let largest_size = sizes.iter().copied().fold(0.0, f64::max);
    let columns = number(p, "columns", 2.0, 1.0..=50.0)?;
    if columns.fract() != 0.0 {
        return Err(bad(C, "`columns` must be a whole number 1..50"));
    }
    let columns = columns as usize;
    let gap = number(p, "gap", 12.0, 0.0..=1000.0)?;
    let margin = number(p, "margin", 36.0, 0.0..=1000.0)?;
    let all_styles = switch_or(p, "allStyles", false, C)?;
    let labels = switch_or(p, "labels", true, C)?;
    let new_artboards = switch_or(p, "newArtboards", true, C)?;
    let families = families(p, db)?;

    // Each entry's font: (family, style); no style for the family's Regular or closest style.
    let mut fonts: Vec<(String, Option<String>)> = vec![];
    for f in &families {
        let styles = if all_styles { db.styles(f) } else { vec![] };
        if styles.is_empty() {
            fonts.push((f.clone(), None));
        } else {
            fonts.extend(styles.into_iter().map(|st| (f.clone(), Some(st))));
        }
        if fonts.len().saturating_mul(sizes.len()) > MAX_FONTS {
            return Err(bad(C, format!("a sheet sets at most {MAX_FONTS} entries: give `filter` or `families`, or use fewer sizes")));
        }
    }

    let label = largest_size.min(LABEL_SIZE);
    // The artboard named, else `activeArtboard` (a replay of the journal), else the view's active
    // one, which the journal entry then records as `activeArtboard` so a replay uses the same artboard.
    let named = artboard_at(&s.doc()?.doc, p, "artboard", C)?;
    let active = match named.or(artboard_at(&s.doc()?.doc, p, "activeArtboard", C)?) {
        Some(i) => i,
        None => {
            let st = s.doc()?;
            let i = active_artboard(st);
            if i < st.doc.artboards.len() {
                s.note_journal("activeArtboard", json!(i));
            }
            i
        }
    };
    let st = s.doc()?;
    let d = &st.doc;
    let template = d.artboards.get(active).cloned();
    let page = template.as_ref().map_or(LETTER, |a| a.rect);
    let right = d.artboards.iter().map(|a| a.rect.x1).fold(page.x1, f64::max);
    let system_layout = d.setup.system_layout;
    let parent = st.target_parent()?;
    // An entry's first baseline is at least one line's size below its top, and the entry at least
    // this tall; the fonts are only laid out when the page has room for that.
    let (least_above, least_height) = (if labels { label } else { largest_size }, if labels { label } else { 0.0 } + largest_size * 1.5);
    let (inner_w, inner_h) = (page.width() - 2.0 * margin, page.height() - 2.0 * margin);
    let column_w = (inner_w - gap * (columns - 1) as f64) / columns as f64;
    let no_room = || bad(C, "the margin, gap and columns leave no room for a font on the artboard");
    if column_w <= 0.0 || inner_h < least_height {
        return Err(no_room());
    }

    let label_style = {
        let mut style = new_type_style(s, &json!({ "size": label }), C)?;
        style.leading = Some(label * 1.2);
        style
    };
    // Each entry laid out at the origin, and how far its laid-out ink reaches above and below its first baseline.
    let mut laid: Vec<(String, TextObject, (f64, f64))> = Vec::with_capacity(fonts.len() * sizes.len());
    let mut skipped: Vec<String> = vec![];
    // The entries whose font lacks a glyph needed by the sample.
    let mut fallback: Vec<String> = vec![];
    for (family, style) in fonts {
        let sample_style = new_type_style(s, &json!({ "size": largest_size, "font": family, "style": style }), C)?;
        let name = match &style {
            Some(st) => format!("{family} {st}"),
            None => family.clone(),
        };
        // A font that doesn't load is drawn in the fallback font, and a style that doesn't in the
        // family's closest style: either is left out. A composite font is left out when a part
        // that sets the sample names a font or style that doesn't load.
        let composite = db.composite_font(&family).is_some();
        // Layout picks a font for each character as typed, then draws All Caps type, and the
        // lowercase letters of Small Caps type, in capitals in that font, so coverage is checked on both.
        let caps = sample_style.all_caps || sample_style.small_caps.is_some();
        let (loads, covers) = if composite {
            // Glyph coverage is checked on the characters layout draws, in the sample's numeral system.
            let covers = db.composite_cased_coverage(&family, &[text.as_str()], sample_style.digits, caps).is_none_or(|c| c.lacking.is_empty());
            (db.composite_coverage(&family, &[text.as_str()]).is_some_and(|c| c.status == FontMatch::Exact), covers)
        } else {
            let wanted = db.canonical(&family, "").0;
            match db.face(&sample_style.font_family, &sample_style.font_style) {
                Some(face) if face.family.eq_ignore_ascii_case(&wanted) && style.as_ref().is_none_or(|st| face.style.eq_ignore_ascii_case(st)) => {
                    let drawn = |t: &str| vectorcraft_text::drawn_chars(t, sample_style.digits).all(|c| face.covers(c));
                    let capitals = || text.chars().flat_map(char::to_uppercase).collect::<String>();
                    (true, drawn(&text) && (!caps || drawn(&capitals())))
                }
                _ => (false, true),
            }
        };
        if !loads {
            skipped.push(name);
            continue;
        }
        if !covers {
            fallback.push(name.clone());
        }
        for &size in &sizes {
            let entry = if sizes.len() > 1 { format!("{name} · {size} pt") } else { name.clone() };
            let mut sample = sample_style.clone();
            sample.size = size;
            sample.leading = Some(size * 1.2);
            let sample = TextRun::new(text.clone(), sample);
            let (first, more) = if labels {
                let mut label = label_style.clone();
                label.size = size.min(LABEL_SIZE);
                label.leading = Some(label.size * 1.2);
                (TextRun::new(format!("{entry}\n"), label), Some(sample))
            } else {
                (sample, None)
            };
            let t = laid_out(first, more, system_layout);
            let extent = ink_extent(&t);
            laid.push((entry, t, extent));
        }
    }
    if laid.is_empty() {
        return Err(bad(C, "none of the fonts could be loaded"));
    }

    // Each page's layout: each entry's first baseline as far below its top as its ink reaches above
    // it, a row as tall as the tallest entry with the gap below it, and the rows that fit inside the margin.
    let height = laid.iter().map(|(.., (a, b))| a.max(least_above) + b).fold(least_height, f64::max);
    let pitch = height + gap;
    if inner_h < height {
        return Err(no_room());
    }
    let rows = (((inner_h + gap) / pitch).floor() as usize).max(1);
    let per_page = rows * columns;
    // Where page `k` starts: the active artboard, then to the right of every artboard.
    let page_x = |k: usize| if k == 0 { page.x0 } else { right + ARTBOARD_GAP + (k - 1) as f64 * (page.width() + ARTBOARD_GAP) };
    let mut entries: Vec<(String, TextObject)> = Vec::with_capacity(laid.len());
    for (i, (name, mut t, (above, _))) in laid.into_iter().enumerate() {
        let (k, j) = (i / per_page, i % per_page);
        let (col, row) = (j / rows, j % rows);
        let x = page_x(k) + margin + col as f64 * (column_w + gap);
        let baseline = page.y0 + margin + row as f64 * pitch + above.max(least_above);
        // The layout is in text space, so moving the type keeps it.
        t.xf = Affine::translate((x, baseline));
        entries.push((name, t));
    }
    let count = entries.len();
    let pages = count.div_ceil(per_page);
    let boards: Vec<Rect> = (1..pages).map(|k| Rect::new(page_x(k), page.y0, page_x(k) + page.width(), page.y1)).collect();
    let template = template.filter(|_| new_artboards);
    let (gid, added) = s.edit("Create Font Sheet", |d, sel| {
        let mut added = vec![];
        if let Some(template) = template {
            for rect in boards {
                let mut a = template.clone();
                a.id = d.next_artboard_id();
                a.name = format!("Artboard {}", d.artboards.len() + 1);
                a.rect = rect;
                a.locked = false;
                d.artboards.push(a);
                added.push(d.artboards.len() - 1);
            }
        }
        let children: Vec<Arc<Node>> = entries
            .into_iter()
            .map(|(name, t)| {
                let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
                n.name = Some(name);
                Arc::new(n)
            })
            .collect();
        let gid = d.alloc_id();
        let mut g = Node::new(gid, NodeKind::Group { children, clip: false });
        g.name = Some("Font Sheet".into());
        d.insert(parent, usize::MAX, g)?;
        sel.set([gid]);
        Ok((gid, added))
    })?;
    let mut out = json!({ "id": gid.0, "count": count, "skipped": skipped, "fallback": fallback, "artboards": added });
    let warnings: Vec<String> = skipped_warning(&skipped).into_iter().chain(fallback_warning(&fallback)).collect();
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
    }
    Ok(out)
}

/// The warning a sheet with entries whose font lacks a glyph of the sample gives, naming the first few.
fn fallback_warning(fallback: &[String]) -> Option<String> {
    const NAMED: usize = 5;
    let (first, more) = (fallback.iter().take(NAMED).cloned().collect::<Vec<_>>(), fallback.len().saturating_sub(NAMED));
    match (first.is_empty(), more) {
        (true, _) => None,
        (false, 0) => Some(format!("{} font(s) lack glyphs for the sample: {}", fallback.len(), first.join(", "))),
        (false, more) => Some(format!("{} font(s) lack glyphs for the sample: {} and {more} more", fallback.len(), first.join(", "))),
    }
}

/// Point type set in `first` and then `more`, with its first baseline at the origin, laid out.
fn laid_out(first: TextRun, more: Option<TextRun>, system_layout: bool) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, "", first.style.clone());
    t.runs = std::iter::once(first).chain(more).collect();
    // Every paragraph is aligned left, right-to-left ones too, so each starts at the column's edge.
    t.para = vectorcraft_doc::ParaStyle { justify: vectorcraft_doc::Justify::Left, ..new_type_para() };
    t.system_layout = system_layout;
    t.normalize_paras();
    let layout = vectorcraft_text::layout(FontDb::global(), &t);
    t.cached_bounds = Some(layout.bounds);
    t.cached_baselines = layout.baselines();
    let mut ink = layout.run_ink_bounds.clone();
    for (run, bar) in vectorcraft_text::decorations(&layout, FontDb::global(), &t) {
        if let Some(bounds) = ink.get_mut(run) {
            let bar = bar.bounding_box();
            *bounds = Some(bounds.map_or(bar, |bounds| bounds.union(bar)));
        }
    }
    t.cached_ink = Some((layout.bounds, ink.iter().copied().flatten().reduce(|a, b| a.union(b))));
    if t.runs.len() == 2
        && let (Some(label), Some(sample)) = (ink[0], ink[1])
    {
        let overlap = label.y1 - sample.y0;
        if overlap > 0.0
            && let Some(run) = t.runs.get_mut(1)
        {
            run.style.leading = Some(run.style.leading.unwrap_or(run.style.size * 1.2) + overlap);
            refresh_bounds(&mut t);
        }
    }
    t
}

/// How far the ink of laid-out type `t` reaches above and below its first baseline, underline and
/// strikethrough bars included; none when nothing draws.
fn ink_extent(t: &TextObject) -> (f64, f64) {
    t.cached_ink.and_then(|(_, ink)| ink).map_or((0.0, 0.0), |b| ((-b.y0).max(0.0), b.y1.max(0.0)))
}

/// The warning a sheet that left fonts out gives, naming the first few.
fn skipped_warning(skipped: &[String]) -> Option<String> {
    const NAMED: usize = 5;
    let (first, more) = (skipped.iter().take(NAMED).cloned().collect::<Vec<_>>(), skipped.len().saturating_sub(NAMED));
    match (first.is_empty(), more) {
        (true, _) => None,
        (false, 0) => Some(format!("{} font(s) could not be loaded and were left out: {}", skipped.len(), first.join(", "))),
        (false, more) => Some(format!("{} font(s) could not be loaded and were left out: {} and {more} more", skipped.len(), first.join(", "))),
    }
}

#[cfg(test)]
mod tests;
