//! The cursor art table `assets/cursors/map.toml`: which `Cursor` gets which icon, at which
//! hotspot, with which badge. Rows are written by `cargo xtask cursors-import` as polished art
//! lands, or by hand. A variant with no row keeps the art `tool_cursor`'s match draws.
//!
//! ```toml
//! [[cursor]]
//! id = "PenAdd"            # the Cursor variant's design id (`RotateToward3` for an octant)
//! icon = "pen-tool"        # the icon name (a catalog name or an app `cursor-*` asset)
//! hotspot = [2.0, 2.0]     # in the icon's 24-unit box; required unless `pointer` is set
//! badge = "Add"            # optional: an app-drawn badge beside the icon
//!
//! [[cursor]]
//! id = "Slice"
//! pointer = "Crosshair"    # "Arrow" or "Crosshair": the painted pointer the icon rides beside
//! icon = "slice"
//!
//! [[cursor]]
//! id = "GroupSelection"    # no icon or pointer: a badge beside the system arrow
//! badge = "Add"
//! ```

use craft::behavior::{CountMark, CursorBadge, PointerGlyph};
use egui::Vec2;

/// How a cursor's look is composed from the table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Art {
    /// A tool icon at `hotspot`, with `badge` beside it.
    Tool { icon: &'static str, hotspot: Vec2, badge: Option<CursorBadge> },
    /// The `pointer` with the icon below and right of it, and an optional badge.
    Pointer { pointer: PointerGlyph, icon: &'static str, badge: Option<CursorBadge> },
    /// The system arrow with `badge` beside it.
    Badged { badge: CursorBadge },
}

/// The badge names `badge` takes.
fn badge(name: &str) -> Option<CursorBadge> {
    Some(match name {
        "Add" => CursorBadge::Add,
        "Subtract" => CursorBadge::Subtract,
        "Intersect" => CursorBadge::Intersect,
        "Copy" => CursorBadge::Copy,
        "NotAllowed" => CursorBadge::NotAllowed,
        "Scissors" => CursorBadge::Scissors,
        "Close" => CursorBadge::Close,
        "Move" => CursorBadge::Move,
        "Arrow" => CursorBadge::Arrow,
        "Target" => CursorBadge::Target,
        "Continue" => CursorBadge::Continue,
        "CountAdd" => CursorBadge::Count(CountMark::Add),
        "CountMove" => CursorBadge::Count(CountMark::Move),
        "CountDelete" => CursorBadge::Count(CountMark::Delete),
        "Corner" => CursorBadge::Corner,
        _ => return None,
    })
}

/// The table's rows, parsed once. Malformed rows are dropped with a log line: a cursor with a
/// dropped row keeps the look its code draws.
fn rows() -> &'static [(&'static str, Art)] {
    static ROWS: std::sync::OnceLock<Vec<(&'static str, Art)>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| parse(include_str!(concat!(env!("OUT_DIR"), "/cursor_map.toml"))))
}

/// The `Cursor` design id `id` names, or `None`.
pub(super) fn find(id: &str) -> Option<Art> {
    rows().iter().find(|(key, _)| *key == id).map(|(_, art)| *art)
}

/// The rows, for checks.
#[cfg(test)]
pub(super) fn entries() -> &'static [(&'static str, Art)] {
    rows()
}

fn parse(src: &'static str) -> Vec<(&'static str, Art)> {
    let mut out: Vec<(&'static str, Art)> = Vec::new();
    let mut row = Row::default();
    let mut at = 0;
    for line in src.lines() {
        at += 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = strip_comment(line).trim_end();
        if line.is_empty() {
            continue;
        }
        if line == "[[cursor]]" {
            finish(&mut out, std::mem::take(&mut row), at);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            log::warn!("map.toml:{at}: not a `key = value` line: {line:?}");
            row.invalid = true;
            continue;
        };
        match key.trim() {
            "id" => row.id = unquote(value),
            "icon" => row.icon = unquote(value),
            "hotspot" => row.hotspot = pair(value),
            "badge" => match unquote(value).and_then(badge) {
                Some(found) => row.badge = Some(found),
                None => {
                    log::warn!("map.toml:{at}: unknown badge {value:?}");
                    row.invalid = true;
                }
            },
            "pointer" => match unquote(value) {
                Some("Arrow") => row.pointer = Some(PointerGlyph::Arrow),
                Some("Crosshair") => row.pointer = Some(PointerGlyph::Crosshair),
                other => {
                    log::warn!("map.toml:{at}: unknown pointer {other:?}");
                    row.invalid = true;
                }
            },
            key => log::warn!("map.toml:{at}: unknown key {key:?}"),
        }
    }
    finish(&mut out, row, at);
    out
}

#[derive(Default)]
struct Row<'a> {
    id: Option<&'a str>,
    icon: Option<&'a str>,
    hotspot: Option<Vec2>,
    badge: Option<CursorBadge>,
    pointer: Option<PointerGlyph>,
    invalid: bool,
}

/// `line` without a TOML `#` comment that is outside quoted strings.
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' && q == '"' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '#' => return &line[..i],
                _ => {}
            },
        }
    }
    line
}

fn finish(out: &mut Vec<(&'static str, Art)>, row: Row<'static>, at: usize) {
    if row.invalid {
        return;
    }
    let Some(id) = row.id else { return };
    let art = match (row.pointer, row.icon, row.hotspot, row.badge) {
        (Some(pointer), Some(icon), _, badge) => Some(Art::Pointer { pointer, icon, badge }),
        (None, Some(icon), Some(hotspot), badge) => Some(Art::Tool { icon, hotspot, badge }),
        (None, Some(_), None, _) => {
            log::warn!("map.toml:{at}: {id} has an icon but no hotspot");
            None
        }
        (None, None, _, Some(badge)) => Some(Art::Badged { badge }),
        _ => {
            log::warn!("map.toml:{at}: {id} is empty");
            None
        }
    };
    if let Some(art) = art {
        if out.iter().any(|(known, _)| *known == id) {
            log::warn!("map.toml:{at}: {id} is listed twice");
            return;
        }
        out.push((id, art));
    }
}

/// `value` as a quoted string's content (the borrow is `'static` because the whole table is
/// `include_str!`ed).
fn unquote(value: &'static str) -> Option<&'static str> {
    value.trim().strip_prefix('"').and_then(|v| v.strip_suffix('"'))
}

/// `value` as an `[x, y]` pair.
fn pair(value: &str) -> Option<Vec2> {
    let inner = value.trim().strip_prefix('[')?.strip_suffix(']')?;
    let (x, y) = inner.split_once(',')?;
    let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
    (x.is_finite() && y.is_finite()).then(|| Vec2::new(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_pointer_and_badged_rows() {
        let src: &'static str = "[[cursor]]\nid = \"PenAdd\"\nicon = \"pen-tool\"\nhotspot = [2.0, 2.0]\nbadge = \"Add\"\n\n\
            [[cursor]]\nid = \"Slice\"\npointer = \"Crosshair\"\nicon = \"slice\"\n\n\
            [[cursor]]\nid = \"GroupSelection\"\nbadge = \"Add\"\n";
        let rows = parse(src);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].1, Art::Tool { icon: "pen-tool", hotspot: Vec2::new(2.0, 2.0), badge: Some(CursorBadge::Add) });
        assert_eq!(rows[1].1, Art::Pointer { pointer: PointerGlyph::Crosshair, icon: "slice", badge: None });
        assert_eq!(rows[2].1, Art::Badged { badge: CursorBadge::Add });
    }

    #[test]
    fn accepts_inline_comments_and_rejects_bad_optional_fields() {
        let src: &'static str = "[[cursor]]\nid = \"Pen#Add\" # name\nicon = \"pen-tool\"\nhotspot = [2.0, 2.0] # tip\nbadge = \"Add\" # chip\n\n\
            [[cursor]]\nid = \"BadBadge\"\nicon = \"i\"\nhotspot = [1, 2]\nbadge = \"Ad\"\n\n\
            [[cursor]]\nid = \"BadPointer\"\nicon = \"i\"\nhotspot = [1, 2]\npointer = \"Pointer\"\n";
        let rows = parse(src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "Pen#Add");
        assert_eq!(rows[0].1, Art::Tool { icon: "pen-tool", hotspot: Vec2::new(2.0, 2.0), badge: Some(CursorBadge::Add) });
    }

    #[test]
    fn drops_bad_rows_and_keeps_the_first_of_a_repeated_id() {
        let src: &'static str = "[[cursor]]\nid = \"A\"\nicon = \"i\"\n\n\
            [[cursor]]\nid = \"B\"\nicon = \"i\"\nhotspot = [1, 2]\n\n\
            [[cursor]]\nid = \"B\"\nicon = \"j\"\nhotspot = [3, 4]\n";
        let rows = parse(src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, Art::Tool { icon: "i", hotspot: Vec2::new(1.0, 2.0), badge: None });
    }
}
