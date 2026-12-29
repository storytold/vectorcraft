//! What the effects that keep filters may hold together. Each object's effects have a copy of the XML of
//! each filter in its list, so a short SVG could ask for far more memory than its own length.

use std::sync::Arc;

use super::files::{LINKED_FROM_FILTER, MAX_FILTER_FILES, TOO_MANY_PICTURES};

/// Most bytes of XML copied into the objects' effects, once for each filter of each object. An object that
/// is left out after its effects are made counts too, so that this also limits the copying.
pub(super) const MAX_KEPT_XML: usize = 256 << 20;

/// Most bytes of XML copied for comparisons in one import, across all comparisons. Past this limit,
/// a use of a symbol with filters comes in as plain art and counts with the document's art.
const MAX_COMPARED_XML: u64 = 4 << 30;

/// The bytes that effects hold.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Held {
    /// The XML of the filters, with the data URLs in it.
    pub(super) xml: usize,
    /// The part of it that is data URLs of files the filters link to and, in the filters longer than
    /// [`vectorcraft_doc::SvgFilter::MAX_XML`], of all pictures.
    pub(super) pictures: usize,
    /// Does a filter link to a file?
    pub(super) has_files: bool,
}

impl Held {
    pub(super) fn and(self, more: Held) -> Held {
        Held {
            xml: self.xml.saturating_add(more.xml),
            pictures: self.pictures.saturating_add(more.pictures),
            has_files: self.has_files || more.has_files,
        }
    }

    /// Adds `more` when that stays within the limits.
    fn add(&mut self, more: Held) -> Result<(), Past> {
        let all = self.and(more);
        if all.pictures > MAX_FILTER_FILES {
            return Err(if more.has_files { Past::Files } else { Past::Pictures });
        }
        if all.xml > MAX_KEPT_XML {
            return Err(Past::Xml);
        }
        *self = all;
        Ok(())
    }
}

/// The limit that the filters of an object would pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Past {
    /// [`MAX_FILTER_FILES`], by filters that link to files.
    Files,
    /// [`MAX_FILTER_FILES`], by filters that link to no file.
    Pictures,
    /// [`MAX_KEPT_XML`] or [`MAX_COMPARED_XML`].
    Xml,
}

impl Past {
    /// The warning that filters were left out for it.
    pub(super) fn warning(self) -> String {
        match self {
            Past::Files => LINKED_FROM_FILTER.into(),
            Past::Pictures => TOO_MANY_PICTURES.into(),
            Past::Xml => format!("filters were left out: the objects' copies of them would take more than {} MB", MAX_KEPT_XML >> 20),
        }
    }
}

/// Whether the filters of each object of some art fitted, in the order they were converted.
pub(super) type Outcomes = Arc<[Option<Past>]>;

/// How the filters of the art being made are counted.
#[derive(Debug, Default)]
pub(super) enum Count {
    /// With all the art of the document.
    #[default]
    Document,
    /// The same, and each outcome is noted.
    Noted(Vec<Option<Past>>),
    /// Apart from the document, for art made only to be compared with the art that had the outcomes
    /// `noted`: filters that didn't fit there don't fit here.
    Compared { noted: Outcomes, next: usize, held: Held },
}

impl Count {
    pub(super) fn compared(noted: &Outcomes) -> Self {
        Count::Compared { noted: Arc::clone(noted), next: 0, held: Held::default() }
    }

    /// The outcomes noted.
    pub(super) fn outcomes(self) -> Outcomes {
        match self {
            Count::Noted(noted) => noted.into(),
            Count::Document => Arc::from([]),
            Count::Compared { noted, .. } => noted,
        }
    }
}

/// What the effects of the objects made so far hold.
#[derive(Debug, Default)]
pub(super) struct FilterBudget {
    held: Held,
    count: Count,
    /// Bytes of XML copied so far for comparisons in this import.
    compared: u64,
}

impl FilterBudget {
    /// Counts in `count` from here on, and gives how it counted before.
    pub(super) fn replace_count(&mut self, count: Count) -> Count {
        std::mem::replace(&mut self.count, count)
    }

    pub(super) fn is_comparing(&self) -> bool {
        matches!(self.count, Count::Compared { .. })
    }

    /// Counts `held`, what the effects of one more object would hold, when that fits.
    pub(super) fn take(&mut self, held: Held) -> Result<(), Past> {
        match &mut self.count {
            Count::Document => self.held.add(held),
            Count::Noted(noted) => {
                let outcome = self.held.add(held);
                noted.push(outcome.err());
                outcome
            }
            Count::Compared { noted, next, held: compared } => {
                let past = noted.get(*next).copied().flatten();
                *next += 1;
                if let Some(past) = past {
                    return Err(past);
                }
                let total = self.compared.saturating_add(held.xml as u64);
                if total > MAX_COMPARED_XML {
                    return Err(Past::Xml);
                }
                compared.add(held)?;
                self.compared = total;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn xml(xml: usize) -> Held {
        Held { xml, pictures: 0, has_files: false }
    }

    /// The data URLs of files and of other pictures have a limit together, within that of all XML. What
    /// doesn't fit isn't counted, so a shorter filter after it still fits.
    #[test]
    fn pictures_and_xml_have_a_limit_each() {
        let mut budget = FilterBudget::default();
        let files = |length: usize| Held { xml: length, pictures: length, has_files: true };
        let pictures = |length: usize| Held { has_files: false, ..files(length) };
        assert_eq!(budget.take(files(MAX_FILTER_FILES - 2)), Ok(()));
        assert_eq!(budget.take(files(3)), Err(Past::Files));
        assert_eq!(budget.take(pictures(3)), Err(Past::Pictures));
        assert_eq!(budget.take(pictures(1)), Ok(()));
        assert_eq!(budget.take(files(1)), Ok(()));
        assert_eq!(budget.take(xml(MAX_KEPT_XML - MAX_FILTER_FILES + 1)), Err(Past::Xml));
        assert_eq!(budget.take(xml(MAX_KEPT_XML - MAX_FILTER_FILES)), Ok(()));
        assert_eq!(budget.take(xml(1)), Err(Past::Xml));
    }

    /// Art made to be compared has the outcomes of the art it is compared with, whatever the document
    /// holds by then, and leaves the document's count as it is.
    #[test]
    fn compared_art_repeats_the_outcomes() {
        let mut budget = FilterBudget::default();
        budget.take(xml(MAX_KEPT_XML - 10)).unwrap();
        let outer = budget.replace_count(Count::Noted(vec![]));
        assert_eq!([4, 7, 5].map(|n| budget.take(xml(n))), [Ok(()), Err(Past::Xml), Ok(())]);
        let noted = budget.replace_count(outer).outcomes();
        assert_eq!(budget.take(xml(1)), Ok(()));
        for _ in 0..2 {
            let outer = budget.replace_count(Count::compared(&noted));
            assert_eq!([4, 7, 5].map(|n| budget.take(xml(n))), [Ok(()), Err(Past::Xml), Ok(())]);
            // Art with more filters than the first has them counted on their own.
            assert_eq!(budget.take(xml(MAX_KEPT_XML)), Err(Past::Xml));
            budget.replace_count(outer);
        }
        assert_eq!(budget.take(xml(1)), Err(Past::Xml));
    }

    #[test]
    fn compared_xml_has_one_limit_across_comparisons() {
        let mut budget = FilterBudget { compared: MAX_COMPARED_XML - 1, ..FilterBudget::default() };
        let noted = Count::Noted(vec![None, None]).outcomes();
        let outer = budget.replace_count(Count::compared(&noted));
        assert_eq!(budget.take(xml(2)), Err(Past::Xml));
        assert_eq!(budget.take(xml(1)), Ok(()));
        budget.replace_count(Count::compared(&noted));
        assert_eq!(budget.take(xml(1)), Err(Past::Xml));
        budget.replace_count(outer);
        assert_eq!(budget.take(xml(1)), Ok(()));
    }
}
