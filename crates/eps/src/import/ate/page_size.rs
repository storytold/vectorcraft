//! PDF matrices give drawn em dimensions, not independent font size and character scales.
//! Recover those attributes only where the editing copy agrees with the text on the page.

use std::collections::{HashMap, HashSet};

use vectorcraft_doc::{Document, NodeKind, TextKind, TextObject, cancel};

use super::{FrameKind, Story, Texts, frame_turn};

/// Recover editable character sizes on selected AI pages, without importing other artboards.
pub fn recover_ai_page_sizes(doc: &mut Document, decoded: &[u8]) {
    if let Some(texts) = Texts::read(decoded) {
        texts.recover_page_sizes(doc);
    }
}

#[derive(Clone, PartialEq)]
struct Metrics {
    family: String,
    face: String,
    size: f64,
    width: f64,
    height: f64,
}

impl Metrics {
    fn of(story: &Story) -> Option<Self> {
        let [frame @ (FrameKind::Point(_) | FrameKind::Area(..))] = story.frames.as_slice() else { return None };
        let (scale, turn) = frame_turn(frame, false)?;
        let [a, b, c, d, ..] = turn.as_coeffs();
        if story.vertical || (a - d).abs() > 1e-6 || (b + c).abs() > 1e-6 {
            return None;
        }
        let (_, src) = story.runs.first()?;
        let (family, face, _) = src.font.as_ref()?;
        if story.runs.iter().any(|(_, s)| (s.size, s.h_scale, s.v_scale, &s.font) != (src.size, src.h_scale, src.v_scale, &src.font)) {
            return None;
        }
        let size = src.size * scale;
        Some(Self { family: family.clone(), face: face.clone(), size, width: size * src.h_scale, height: size * src.v_scale })
    }

    fn local_size(&self, t: &TextObject) -> Option<f64> {
        let xf = t.style_scale()?;
        let size = self.size / xf.points;
        if !(0.1..=1296.0).contains(&size) {
            return None;
        }
        t.runs
            .iter()
            .all(|run| {
                let s = &run.style;
                s.font_family.eq_ignore_ascii_case(&self.family)
                    && s.font_style.eq_ignore_ascii_case(&self.face)
                    && (s.size * s.v_scale / 100.0 * xf.points - self.height).abs() < 0.001
                    && (s.size * s.h_scale / 100.0 * xf.points * xf.horizontal - self.width).abs() < 0.001
            })
            .then_some(size)
    }
}

// Equal labels need not be ambiguous: two copies of 40 pt at 125% height are distinct
// from 50 pt at 100% by their drawn widths. If both axes coincide, don't guess.
fn matched_size(candidates: &[Metrics], t: &TextObject) -> Option<f64> {
    let mut sizes = candidates.iter().filter_map(|m| m.local_size(t));
    let first = sizes.next()?;
    (sizes.all(|s| (s - first).abs() < 1e-6) && t.runs.iter().any(|r| (r.style.size - first).abs() > 1e-6)).then_some(first)
}

fn key(text: &str) -> String {
    text.trim_end_matches(['\r', '\n']).replace(['\r', '\x03', '\u{2028}'], "\n")
}

impl Texts {
    pub(in crate::import) fn recover_page_sizes(&self, doc: &mut Document) {
        let mut page = Vec::new();
        doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind
                && !t.vertical
                && matches!(t.kind, TextKind::Point | TextKind::Area { .. })
            {
                page.push((n.id, key(&t.plain_text())));
            }
        });
        if page.is_empty() || self.stories.len() > super::MAX_FRAMES {
            return;
        }
        let labels: HashSet<_> = page.iter().map(|(_, s)| s.as_str()).collect();
        let mut candidates: HashMap<String, Option<Vec<Metrics>>> = HashMap::new();
        for i in 0..self.stories.len() {
            if cancel::is_cancelled() {
                return;
            }
            let Some(story) = self.story(i) else { continue };
            let Some(metrics) = Metrics::of(&story) else { continue };
            let mut register = |text: String| {
                if !labels.contains(text.as_str()) {
                    return;
                }
                let entry = candidates.entry(text).or_insert_with(|| Some(Vec::new()));
                if let Some(list) = entry
                    && !list.contains(&metrics)
                {
                    if list.len() < 32 {
                        list.push(metrics.clone());
                    } else {
                        *entry = None;
                    }
                }
            };
            register(key(&story.text));
            // Some PDF readers emit each row of an area story as a separate point object.
            // Do not use substring matching: require every source row to fit, in order.
            if let Some(rows) = source_rows(&story)
                && rows.iter().all(|row| labels.contains(row))
            {
                for row in rows {
                    register(row.to_owned());
                }
            }
        }
        let paths = doc.index_paths(page.iter().map(|(id, _)| *id));
        for (id, text) in page {
            let Some(Some(list)) = candidates.get(&text) else { continue };
            let Some(node) = paths.get(&id).and_then(|p| doc.node_mut_at(p)) else { continue };
            let NodeKind::Text(t) = &mut node.kind else { continue };
            let Some(size) = matched_size(list, t) else { continue };
            for run in &mut t.runs {
                let s = &mut run.style;
                let ratio = s.size / size;
                s.size = size;
                s.h_scale *= ratio;
                s.v_scale *= ratio;
            }
        }
    }
}

/// Full-width CJK with no extra spacing: the advance in ems counts the characters.
/// Accept a split only if it also respects every hard break and consumes the entire story.
pub(super) fn source_rows(story: &Story) -> Option<Vec<&str>> {
    if story.line_widths.len() < 2 || !matches!(story.frames.as_slice(), [FrameKind::Area(..)]) {
        return None;
    }
    let mut text = story.text.strip_suffix('\r').unwrap_or(&story.text);
    let style = &story.runs.first()?.1;
    let em = style.size * style.h_scale;
    if story.runs.iter().any(|(_, s)| s.tracking != 0.0)
        || !text.chars().all(|c| matches!(c,'\u{3000}'..='\u{9fff}'|'\u{ff01}'..='\u{ff60}'|'\r'|'\x03'))
    {
        return None;
    }
    let mut rows = vec![];
    for w in &story.line_widths {
        let width = (*w)?;
        let count = (width / em).round();
        if !(1.0..=super::MAX_STORY as f64).contains(&count) || (width - count * em).abs() > 0.01 {
            return None;
        }
        let end = text.char_indices().nth(count as usize).map_or(text.len(), |(i, _)| i);
        let (row, rest) = text.split_at(end);
        if row.contains(['\r', '\x03']) || row.chars().count() != count as usize {
            return None;
        }
        rows.push(row);
        text = rest.strip_prefix(['\r', '\x03']).unwrap_or(rest);
    }
    text.is_empty().then_some(rows)
}
