//! The favorites, collections and tags of the user's font library, offered as filters in the font menu
//! ([`LibraryFonts::family_sets`]). The library belongs to another application: it is read and never written.
//!
//! The library is read on a thread of its own, from the first font picker shown on ([`fonts`]), and looked at again
//! at most every [`CHECK_EVERY`] seconds and when the app becomes the active one ([`poll`]), so a change shows
//! without a restart. No library, or one that can't be read, gives no filters and no message.

use std::sync::Arc;

use craft::font_manager::picker::FamilySet;
use craft::ui::runtime::env::Label;

use crate::VectorcraftApp;

#[cfg(not(target_arch = "wasm32"))]
mod reading;
#[cfg(not(target_arch = "wasm32"))]
pub use reading::use_font_library;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use reading::{follow_menu, poll};

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;

/// Seconds between two looks at the library.
#[cfg(not(target_arch = "wasm32"))]
const CHECK_EVERY: f64 = 2.0;

/// The key of the favorites' set in [`craft::font_manager::picker::FontFilters::sets`].
const FAVORITES_SET: &str = "library-favorites";

/// A collection or a tag of the library.
#[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "the web reads no library"))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    /// Its key in [`craft::font_manager::picker::FontFilters::sets`], which holds the library's id for it.
    key: String,
    /// Its name on one line; empty when the library gives none.
    name: Arc<str>,
    /// Its place among the interface's data colors.
    color: u8,
    /// The installed families its members are in.
    families: Vec<String>,
}

/// What the font menu shows of the library.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LibraryFonts {
    /// The installed families with a favorite face; `None` when the library has no favorites.
    favorites: Option<Vec<String>>,
    collections: Vec<Mark>,
    tags: Vec<Mark>,
}

impl LibraryFonts {
    /// The filters of the font menu's Font Library dropdown: the favorites, the collections and the tags. One without
    /// an installed font is listed and can't be chosen. None without a library.
    pub(crate) fn family_sets(&self) -> impl Iterator<Item = FamilySet<'_>> {
        let favorites = self.favorites.iter().map(|families| filter(FAVORITES_SET, tl!("Library Favorites").into(), families));
        favorites.chain(mark_filters(&self.collections, tl!("Collections"))).chain(mark_filters(&self.tags, tl!("Tags")))
    }
}

/// The filters of `marks`, under the heading `section`.
fn mark_filters<'a>(marks: &'a [Mark], section: &'static str) -> impl Iterator<Item = FamilySet<'a>> {
    marks.iter().map(move |mark| {
        let name = if mark.name.is_empty() { tl!("Untitled").into() } else { Label::from(Arc::clone(&mark.name)) };
        filter(&mark.key, name, &mark.families).section(section).series(mark.color)
    })
}

/// The filter `key` of the Font Library dropdown over `families`.
fn filter<'a>(key: &'a str, name: Label, families: &'a [String]) -> FamilySet<'a> {
    let set = FamilySet::new(key, name, families).menu(tl!("Font Library"));
    if families.is_empty() { set.enabled(false).hint(tl!("None of its fonts are installed")) } else { set }
}

/// The library as last read, and its reading.
#[derive(Default)]
pub(crate) struct Runtime {
    fonts: Arc<LibraryFonts>,
    #[cfg(not(target_arch = "wasm32"))]
    reading: reading::Reading,
}

impl Runtime {
    /// The library as last read, without asking for a read.
    pub(crate) fn current(&self) -> &Arc<LibraryFonts> {
        &self.fonts
    }

    /// Shows `fonts` as the library.
    #[cfg(test)]
    pub(crate) fn set_fonts(&mut self, fonts: LibraryFonts) {
        self.fonts = Arc::new(fonts);
    }
}

/// The library as last read, for a font picker about to be shown. The first call starts the reading.
pub(crate) fn fonts(app: &mut VectorcraftApp) -> Arc<LibraryFonts> {
    #[cfg(not(target_arch = "wasm32"))]
    if app.font_library.reading.ask()
        && let Some(ctx) = &app.ui_ctx
    {
        // `poll` starts the read in the next frame.
        ctx.request_repaint();
    }
    Arc::clone(app.font_library.current())
}

/// A library of the given favorites, collections and tags, each a name and its installed families.
#[cfg(test)]
pub(crate) fn library_of(favorites: Option<&[&str]>, collections: &[(&str, &[&str])], tags: &[(&str, &[&str])]) -> LibraryFonts {
    let owned = |families: &[&str]| families.iter().map(|family| (*family).to_owned()).collect::<Vec<_>>();
    let marks = |kind: &str, marks: &[(&str, &[&str])]| {
        let mark = |(color, (at, (name, families))): (u8, (usize, &(&str, &[&str])))| Mark {
            key: format!("library-{kind}:{at}"),
            name: Arc::from(*name),
            color,
            families: owned(families),
        };
        (0..=u8::MAX).cycle().zip(marks.iter().enumerate()).map(mark).collect()
    };
    LibraryFonts { favorites: favorites.map(owned), collections: marks("collection", collections), tags: marks("tag", tags) }
}
