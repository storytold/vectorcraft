//! The names PostScript pages give spot inks: every place a file names an ink (its color spaces, a
//! page device request, a halftone dictionary, the header comments) takes the name from here.

use vectorcraft_doc::Document;
use vectorcraft_doc::ink_names::{NameLimit, ShortenedNames};

use crate::print::HALFTONE_KEYS;

/// The colorant names of the spot swatches of a document.
pub(crate) struct Colorants<'a> {
    doc: &'a Document,
    /// The names of the spot swatches whose own are past [`NameLimit::POSTSCRIPT`].
    shortened: ShortenedNames<'a>,
}

impl<'a> Colorants<'a> {
    pub fn new(doc: &'a Document) -> Self {
        Self { doc, shortened: ShortenedNames::new(doc, NameLimit::POSTSCRIPT) }
    }

    /// The colorant name spot swatch `name` is written under: its own name, except that `All`
    /// (every plate in PostScript) and `None` (no plate) become `All Spot` and `None Spot`,
    /// numbered `All Spot 2`, `All Spot 3`, … past the names of the document's spot swatches. On a
    /// page that the output device separates (`in_rip`) the names in [`HALFTONE_KEYS`] change the
    /// same way. A name past [`NameLimit::POSTSCRIPT`] is cut to it, and numbered when another ink
    /// has the cut name: the name is the same on every page of the document.
    pub fn name(&self, name: &str, in_rip: bool) -> String {
        if let Some(shortened) = self.shortened.get(name) {
            return shortened;
        }
        if name != "All" && name != "None" && !(in_rip && HALFTONE_KEYS.contains(&name)) {
            return name.to_string();
        }
        let taken = |c: &str| self.doc.swatches_iter().any(|s| s.spot && s.name == c);
        let mut colorant = format!("{name} Spot");
        let mut n = 2;
        while taken(&colorant) {
            colorant = format!("{name} Spot {n}");
            n += 1;
        }
        colorant
    }

    /// Those of the spot inks `names` that are written under a shortened name, each with that name.
    pub fn shortened_names<'n>(&self, names: impl Iterator<Item = &'n str>) -> Vec<(String, String)> {
        names.filter_map(|n| Some((n.to_string(), self.shortened.get(n)?))).collect()
    }
}

/// The warnings for the inks `shortened` of a whole file ([`Colorants::shortened_names`]).
pub(crate) fn shortened_warnings<'n>(shortened: impl IntoIterator<Item = &'n (String, String)>) -> Vec<String> {
    NameLimit::POSTSCRIPT.warnings(shortened.into_iter().map(|(name, short)| (name.as_str(), short)), "PostScript")
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint, Swatch};

    use super::*;

    #[test]
    fn long_names_are_shortened_alike_on_every_kind_of_page() {
        let stem = "v".repeat(127);
        let names = [format!("{stem}A"), format!("{stem}B"), stem.clone()];
        let mut d = Document::new(100.0, 100.0);
        let paint = Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1));
        *d.swatches = names.iter().map(|n| Swatch { name: n.clone(), paint: paint.clone(), global: true, spot: true }).collect();
        let colorants = Colorants::new(&d);
        let base = "v".repeat(115);
        for in_rip in [false, true] {
            let written = names.each_ref().map(|n| colorants.name(n, in_rip));
            assert_eq!(written, [format!("{base} 2"), format!("{base} 3"), stem.clone()], "{in_rip}");
        }
        assert!(colorants.shortened_names(std::iter::once(stem.as_str())).is_empty(), "a name of 127 bytes fits");
    }

    /// [`NameLimit::cut`] counts the characters that [`crate::ps::string`] writes.
    #[test]
    fn a_cut_name_fills_its_string() {
        for character in ["~", " ", "(", ")", "\\", "\n", "\t", "\u{7f}", "é", "界", "😀"] {
            let whole = character.repeat(300);
            let cut = NameLimit { bytes: usize::MAX, escaped: 206 }.cut(&whole);
            let one = crate::ps::string(character).len() - 2;
            assert_eq!(crate::ps::string(cut).len() - 2, 206 / one * one, "{character:?}");
        }
    }
}
