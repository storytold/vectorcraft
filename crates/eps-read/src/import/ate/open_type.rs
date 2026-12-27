//! The OpenType keys of a character style of the text document, and the feature tags
//! ([`CharStyle::features`](vectorcraft_doc::CharStyle)) they stand for.
//!
//! Files saved for version 11 write these keys by name (`/Ligatures`, `/DiscretionaryLigatures`,
//! `/FigureStyle`), as [`super::names`] lists them.

use vectorcraft_text::{MAX_STYLE_FEATURES, OtFeatures, explicit_ligatures};

/// The keys that turn one feature on or off: the key, its number, and the feature's tag.
const SWITCHES: [(&str, u32, &str); 8] = [
    ("18", 18, "liga"),
    ("19", 19, "dlig"),
    ("20", 20, "calt"),
    ("23", 23, "frac"),
    ("24", 24, "ordn"),
    ("25", 25, "swsh"),
    ("26", 26, "titl"),
    ("28", 28, "salt"),
];

/// The features that are on without their keys.
const ON_BY_DEFAULT: [&str; 2] = ["liga", "calt"];

/// The key of the figure style, and its number.
const FIGURE_KEY: (&str, u32) = ("30", 30);

/// The features of each figure style, by its value: the font's own figures, tabular lining,
/// proportional oldstyle, proportional lining and tabular oldstyle.
const FIGURES: [&[&str]; 5] = [&[], &["tnum", "lnum"], &["onum", "pnum"], &["pnum", "lnum"], &["onum", "tnum"]];

/// Every key read here, as the reader looks them up.
pub(super) const KEYS: &[&str] = &["18", "19", "20", "23", "24", "25", "26", "28", "30"];

/// The OpenType settings that the keys hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenType {
    /// Whether the feature of each of [`SWITCHES`] is on.
    switches: [bool; SWITCHES.len()],
    /// The place of the figure style in [`FIGURES`].
    figures: usize,
}

impl OpenType {
    /// The settings of a style: `switch` gives the value of an on or off key, `None` where the style
    /// has none that can be read, and `number` that of the figure style. A setting without a value,
    /// or a figure style without a place in the list, is the default.
    pub(super) fn read(switch: impl Fn(&str) -> Option<bool>, number: impl Fn(&str) -> Option<f64>) -> Self {
        let figures = number(FIGURE_KEY.0).and_then(|n| (0..FIGURES.len()).find(|i| *i as f64 == n)).unwrap_or(0);
        Self { switches: SWITCHES.map(|(key, _, tag)| switch(key).unwrap_or(ON_BY_DEFAULT.contains(&tag))), figures }
    }

    /// What the keys can hold of the features `tags` of a character style, of which type is set in
    /// the first [`MAX_STYLE_FEATURES`].
    pub fn of_tags(tags: &[String]) -> Self {
        let all = OtFeatures::from_tags(tags.iter().take(MAX_STYLE_FEATURES).map(String::as_str)).to_tags();
        let has = |tag: &str| all.iter().any(|t| t == tag);
        let switches =
            SWITCHES.map(|(_, _, tag)| if ON_BY_DEFAULT.contains(&tag) { !all.iter().any(|t| t.strip_prefix('-') == Some(tag)) } else { has(tag) });
        // As the OpenType panel's Figure menu shows them, which sets `tnum` or `onum` alone too.
        let figures = match (has("tnum"), has("onum")) {
            (true, false) => 1,
            (false, true) => 2,
            (true, true) => 4,
            (false, false) if has("pnum") && has("lnum") => 3,
            (false, false) => 0,
        };
        Self { switches, figures }
    }

    /// The feature tags that differ from the defaults, in the order the OpenType panel stores them.
    pub fn tags(self) -> Vec<String> {
        let off = SWITCHES
            .iter()
            .zip(self.switches)
            .filter(|((_, _, tag), on)| ON_BY_DEFAULT.contains(tag) && !on)
            .map(|((_, _, tag), _)| format!("-{tag}"));
        let on = SWITCHES
            .iter()
            .zip(self.switches)
            .filter(|((_, _, tag), on)| !ON_BY_DEFAULT.contains(tag) && *on)
            .map(|((_, _, tag), _)| tag.to_string());
        let figures = FIGURES.get(self.figures).copied().unwrap_or_default().iter().map(|tag| tag.to_string());
        let all: Vec<String> = off.chain(on).chain(figures).collect();
        OtFeatures::from_tags(all.iter().map(String::as_str)).to_tags()
    }

    /// The on or off keys and their values.
    pub fn switches(self) -> impl Iterator<Item = (u32, bool)> {
        SWITCHES.into_iter().zip(self.switches).map(|((_, number, _), on)| (number, on))
    }

    /// The key of the figure style and its value.
    pub fn figures(self) -> (u32, i64) {
        (FIGURE_KEY.1, self.figures as i64)
    }
}

impl Default for OpenType {
    fn default() -> Self {
        Self::read(|_| None, |_| None)
    }
}

/// The features `tags` of a character style as the text document gives them back: the same list when
/// it holds them all, else those it holds. A tag [`OtFeatures`] doesn't know isn't held, nor is one
/// that asks for the standard ligatures in loose type too ([`explicit_ligatures`]). Tags past the
/// [`MAX_STYLE_FEATURES`] that type is set in say nothing.
pub fn held_features(tags: &[String]) -> Vec<String> {
    let used = tags.get(..MAX_STYLE_FEATURES).unwrap_or(tags);
    let held = OpenType::of_tags(used).tags();
    let all_known = used.iter().all(|tag| OtFeatures::known_tag(tag));
    let whole = all_known && !explicit_ligatures(used) && OtFeatures::from_tags(used.iter().map(String::as_str)).to_tags() == held;
    if whole { tags.to_vec() } else { held }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|t| t.to_string()).collect()
    }

    /// The figure styles are numbers, and a number without a style is the font's own figures.
    #[test]
    fn a_figure_style_gives_its_features() {
        let figures = |n: f64| OpenType::read(|_| None, |key| (key == "30").then_some(n)).tags();
        assert_eq!(figures(2.0), ["onum", "pnum"]);
        assert_eq!(figures(1.0), ["tnum", "lnum"]);
        for none in [0.0, 5.0, -1.0, 1.5, f64::NAN] {
            assert_eq!(figures(none), Vec::<String>::new(), "{none}");
        }
    }

    /// Features the keys hold come back as they were given, in any order and with tags that turn off
    /// what is off. Of a list with others, the held ones come back alone.
    #[test]
    fn features_without_a_key_are_left_out() {
        let whole = [
            tags(&[]),
            tags(&["-liga", "dlig"]),
            tags(&["swsh", "frac", "ordn"]),
            tags(&["lnum", "tnum", "-onum", "-pnum"]),
            tags(&["pnum", "lnum"]),
            tags(&["onum", "tnum"]),
            tags(&["-calt", "titl", "salt"]),
            // Other ways to say the same.
            tags(&["+dlig", "salt=1", "calt"]),
            tags(&["dlig", "-dlig"]),
        ];
        for list in whole {
            assert_eq!(held_features(&list), list);
        }
        for (list, held) in [
            (tags(&["ss01", "dlig"]), tags(&["dlig"])),
            // The keys have no number for the font's alternate.
            (tags(&["salt=2", "frac"]), tags(&["frac"])),
            // A figure style sets the figures' widths and their form.
            (tags(&["tnum"]), tags(&["tnum", "lnum"])),
            (tags(&["onum"]), tags(&["onum", "pnum"])),
            (tags(&["lnum"]), tags(&[])),
            // A tag that isn't known.
            (tags(&["file-liga", "ordn"]), tags(&["ordn"])),
            // A tag that keeps ligatures on in loose type.
            (tags(&["liga"]), tags(&[])),
        ] {
            assert_eq!(held_features(&list), held, "{list:?}");
        }
        // Type is set in the first features of a long list: one past them changes nothing.
        let mut long = vec!["dlig".to_string(); MAX_STYLE_FEATURES];
        long.push("-liga".to_string());
        assert_eq!(OpenType::of_tags(&long).tags(), ["dlig"]);
        assert_eq!(held_features(&long), long);
    }
}
