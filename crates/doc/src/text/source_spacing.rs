//! The spacing the app that wrote a file set its type's characters with ([`SourceSpacing`]).

use super::source_lines::setting;
use super::{CharStyle, TextObject, text_hash};
use serde::{Deserialize, Serialize};

/// How the file this type came from sets its characters beside each other, kept with the type where
/// shaping it again gives another spacing: every app measures Optical kerning in its own way, and an
/// app that reads only a font's OpenType tables forms none of the ligatures its other tables have.
/// Layout sets the characters by it until the text or what shapes it is edited
/// ([`TextObject::source_spacing_in_use`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceSpacing {
    /// The Optical kerning of the file; `None` when it gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical: Option<OpticalSpacing>,
    /// The file draws letters separately where the font could join them into ligatures.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub separate: bool,
    /// What shapes the characters, as the file had it.
    pub inputs: u64,
}

/// The Optical kerning after the characters of a file's type, by their bytes in the plain text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OpticalSpacing {
    /// The characters with space added or taken off after them, in order, and that space in
    /// thousandths of an em. Unlisted characters have zero kerning unless it is unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<(usize, f64)>,
    /// The characters whose Optical kerning the file does not give, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<usize>,
}

impl OpticalSpacing {
    /// The exclusive bound on the magnitude of a retained adjustment, in thousandths of an em.
    pub const MAX_ABS: f64 = 1e5;

    /// The Optical kerning after the character at `byte`, in thousandths of an em; `None` when the
    /// file doesn't give a usable value.
    pub fn after(&self, byte: usize) -> Option<f64> {
        if self.unknown.binary_search(&byte).is_ok() {
            return None;
        }
        let space = self.spaces.binary_search_by_key(&byte, |(at, _)| *at).ok().and_then(|i| self.spaces.get(i));
        let space = space.map_or(0.0, |(_, space)| *space);
        (space.abs() < Self::MAX_ABS).then_some(space)
    }

    /// This spacing for the text with one character of `len` bytes in place of its characters at bytes `replaced`, the
    /// last of which is at byte `last`. The new character has the kerning after that one.
    pub fn with_one_character(&self, replaced: &std::ops::Range<usize>, last: usize, len: usize) -> Self {
        let place = |byte: usize| match byte {
            _ if byte < replaced.start => Some(byte),
            _ if byte == last => Some(replaced.start),
            _ if byte < replaced.end => None,
            _ => Some(byte - replaced.end + replaced.start + len),
        };
        Self {
            spaces: self.spaces.iter().filter_map(|&(byte, space)| Some((place(byte)?, space))).collect(),
            unknown: self.unknown.iter().filter_map(|&byte| place(byte)).collect(),
        }
    }
}

/// `style` without what only paints its characters or sets them larger, higher or further apart:
/// what is left decides their glyphs and the spaces between them as shares of their size.
fn shaping(style: &CharStyle) -> CharStyle {
    let plain = CharStyle::default();
    CharStyle {
        size: plain.size,
        leading: plain.leading,
        tracking: plain.tracking,
        kerning: plain.kerning,
        baseline_shift: plain.baseline_shift,
        ..setting(style)
    }
}

impl TextObject {
    /// A hash of the text and what shapes its characters. None for vertical type.
    fn spacing_inputs(&self) -> Option<u64> {
        if self.vertical {
            return None;
        }
        let mut parts = vec![];
        // A change of paint splits a run in two that are still set as one.
        let (mut at, mut last) = (0, String::new());
        for run in self.runs.iter().filter(|r| !r.text.is_empty()) {
            let style = serde_json::to_string(&shaping(&run.style)).ok()?;
            if style != last {
                parts.push(format!("{at}{style}"));
                last = style;
            }
            parts.push(run.text.clone());
            at += run.text.len();
        }
        Some(text_hash(parts.iter().map(String::as_str)))
    }

    /// Keep the spacing the type's file set it with: `optical` and `separate` as [`SourceSpacing`]
    /// has them, for the type as it is now. Nothing is kept for vertical type, or without either.
    pub fn keep_source_spacing(&mut self, optical: Option<OpticalSpacing>, separate: bool) {
        self.source_spacing = if separate || optical.is_some() {
            self.spacing_inputs().map(|inputs| Box::new(SourceSpacing { optical, separate, inputs }))
        } else {
            None
        };
    }

    /// The spacing the file this type came from set it with, while its text and what shapes it are
    /// as the file had them.
    pub fn source_spacing_in_use(&self) -> Option<&SourceSpacing> {
        let spacing = self.source_spacing.as_deref()?;
        (self.spacing_inputs() == Some(spacing.inputs)).then_some(spacing)
    }

    /// Take the type as it is now for the type of its file, whose spacing it had in use before a
    /// change that keeps the spacing (its characters scaled with the object).
    pub(super) fn renew_source_spacing(&mut self) {
        if let Some(inputs) = self.spacing_inputs() {
            self.source_spacing.iter_mut().for_each(|spacing| spacing.inputs = inputs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;

    fn kept() -> TextObject {
        let style = CharStyle { optical_kerning: true, size: 20.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "AVAV", style);
        t.keep_source_spacing(Some(OpticalSpacing { spaces: vec![(0, -62.1), (1, 5.9)], unknown: vec![3] }), false);
        t
    }

    /// The spacing holds while the text and its glyphs do: larger, tracked or recolored type is
    /// spaced by the same shares of its size, and other text or another font is not.
    #[test]
    fn the_files_spacing_is_in_use_until_the_text_or_its_shaping_changes() {
        let t = kept();
        let optical = t.source_spacing_in_use().and_then(|s| s.optical.as_ref()).expect("as the file has it");
        assert_eq!([0, 1, 2, 3].map(|byte| optical.after(byte)), [Some(-62.1), Some(5.9), Some(0.0), None]);
        let edited = |edit: fn(&mut TextObject)| {
            let mut t = kept();
            edit(&mut t);
            t.source_spacing_in_use().is_some()
        };
        assert!(edited(|t| t.runs[0].style.size = 31.0));
        assert!(edited(|t| t.runs[0].style.tracking = 50.0));
        assert!(edited(|t| t.runs[0].style.fill = vectorcraft_color::Paint::None));
        assert!(!edited(|t| t.runs[0].text.push('V')));
        assert!(!edited(|t| t.runs[0].style.font_family = "Another".into()));
        assert!(!edited(|t| t.runs[0].style.optical_kerning = false));
        assert!(!edited(|t| t.vertical = true));
    }

    /// A character in place of one or more has the kerning after the last of them, known or not. The characters
    /// before and after them keep theirs, at the bytes they have then.
    #[test]
    fn a_character_in_place_of_others_keeps_the_kerning_after_them() {
        let spacing = |spaces: &[(usize, f64)], unknown: &[usize]| OpticalSpacing { spaces: spaces.to_vec(), unknown: unknown.to_vec() };
        let kept = spacing(&[(0, 1.0), (3, 2.0), (6, 3.0), (12, 4.0)], &[9, 15]);
        for (replaced, last, len, want) in [
            (3..9, 6, 3, spacing(&[(0, 1.0), (3, 3.0), (9, 4.0)], &[6, 12])),
            (3..6, 3, 4, spacing(&[(0, 1.0), (3, 2.0), (7, 3.0), (13, 4.0)], &[10, 16])),
            (6..12, 9, 1, spacing(&[(0, 1.0), (3, 2.0), (7, 4.0)], &[6, 10])),
            (0..3, 0, 3, kept.clone()),
        ] {
            assert_eq!(kept.with_one_character(&replaced, last, len), want, "{len} bytes in place of {replaced:?}");
        }
    }

    #[test]
    fn a_saved_document_keeps_the_spacing_and_other_type_writes_none() {
        let t = kept();
        let saved = serde_json::to_string(&t).unwrap();
        let back: TextObject = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.source_spacing_in_use(), t.source_spacing.as_deref());
        let mut plain = kept();
        plain.keep_source_spacing(None, false);
        assert!(!serde_json::to_string(&plain).unwrap().contains("sourceSpacing"));
    }
}
