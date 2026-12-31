//! Where a block of text stands: its stored box, or the one line the box was drawn around.

use super::{Rec, prop_num, prop_ref};
use crate::records::{LineRec, Prop, RawFile};

/// How much the stored width of a line can differ from the width of a box drawn around it, in points.
const SAME: f64 = 0.05;

/// The box of a text, in its own space with y up.
#[derive(Debug, Clone, Copy)]
pub(super) struct Frame {
    /// The top left corner.
    pub corner: [f64; 2],
    pub size: [f64; 2],
}

impl Frame {
    pub(super) fn of(props: &[Prop]) -> Self {
        let number = |id| prop_num(props, id).unwrap_or(0.0);
        let corner = [number(0x134C), number(0x13DC)];
        let size = [number(0x140C).abs(), number(0x131C).abs()];
        Self { corner, size }
    }

    /// The left end of the baseline of the only line of `story`, when the box is as wide as that line
    /// and hides nothing.
    pub(super) fn baseline(&self, raw: &RawFile, story: u32, props: &[Prop]) -> Option<[f64; 2]> {
        match prop_ref(props, 0x1369).and_then(|id| raw.get(id)) {
            Some(Rec::OnlyLine(line)) if self.is_around(line) && shows(raw, line, story) => Some([line.place[0], line.place[1]]),
            _ => None,
        }
    }

    fn is_around(&self, line: &LineRec) -> bool {
        let [x, y, width] = line.place;
        let below = self.corner[1] - y;
        let as_wide = width > 0.0 && (x - self.corner[0]).abs() <= SAME && (width - self.size[0]).abs() <= SAME;
        as_wide && below > 0.0 && below <= self.size[1]
    }
}

/// Whether `line` has all of the text `story`: one paragraph, with nothing past the end of the box.
/// The stored length can include the paragraph end.
fn shows(raw: &RawFile, line: &LineRec, story: u32) -> bool {
    let Some(Rec::Story { paras }) = raw.get(story) else { return false };
    let [para] = paras.as_slice() else { return false };
    let Some(Rec::Paragraph(para)) = raw.get(*para) else { return false };
    let len = usize::from(line.len);
    line.start == 0 && (len.saturating_sub(1)..=len).contains(&raw.text(para.block).encode_utf16().take(len + 1).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_box_drawn_around_its_line_gives_its_place_to_the_line() {
        let size = [50.0, 21.0];
        let around = |place, size| Frame { corner: [10.0, 100.0], size }.is_around(&LineRec { place, start: 0, len: 4 });
        assert!(around([10.0, 84.0, 50.0], size));
        for (place, why) in [
            ([10.0, 84.0, 40.0], "a box wider than its line"),
            ([15.0, 84.0, 50.0], "a line that starts inside the box"),
            ([10.0, 100.0, 50.0], "a baseline at the top of the box"),
            ([10.0, 70.0, 50.0], "a baseline below the box"),
        ] {
            assert!(!around(place, size), "{why}");
        }
        assert!(!around([10.0, 84.0, 0.0], [0.0, 21.0]), "a line without width");
    }

    /// The text is "ab" with a letter of two UTF-16 units after it.
    #[test]
    fn a_line_shows_the_text_only_when_every_character_of_its_one_paragraph_is_on_it() {
        let para = || Rec::Paragraph(crate::records::ParaRec { block: 1, runs: vec![] });
        let recs = vec![Rec::Str("ab\u{1F600}".into()), para(), Rec::Story { paras: vec![2] }, Rec::Story { paras: vec![2, 2] }];
        let raw = RawFile { version: 9, recs, names: vec![], block_id: 0, props_id: 0, fallback: None };
        let shown = |start, len, story| shows(&raw, &LineRec { place: [0.0; 3], start, len }, story);
        assert!(shown(0, 5, 3) && shown(0, 4, 3));
        assert!(!shown(0, 3, 3), "the last character is past the end of the box");
        assert!(!shown(0, 6, 3) && !shown(0, u16::MAX, 3), "the line extends past the paragraph end");
        assert!(!shown(1, 5, 3), "text before the line");
        assert!(!shown(0, 20, 4), "two paragraphs");
        assert!(!shown(0, 5, 1), "no story");
    }
}
