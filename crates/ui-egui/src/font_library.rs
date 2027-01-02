//! The favorites, collections and tags of the user's font library, offered as filters in the font menu
//! ([`LibraryFonts::family_sets`]). The library belongs to another application: it is read and never written.
//!
//! The library is read on a thread of its own, from the first font picker shown on ([`fonts`]), and looked at again
//! at most every [`CHECK_EVERY`] seconds and when the app becomes the active one ([`poll`]), so a change shows
//! without a restart. No library, or a damaged one, gives no filters and no message. A file that can't be opened keeps
//! the filters as last read.

use std::sync::Arc;

use craft::font_manager::picker::FamilySet;
use craft::ui::runtime::env::Label;

use crate::VectorcraftApp;

/// Whether the main window or another window of the app, such as a floating panel's, is the active one.
pub(crate) fn app_focused(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused || i.raw.viewports.values().any(|window| window.focused == Some(true)))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod reading;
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

/// What the key of each of the library's sets in [`craft::font_manager::picker::FontFilters::sets`] begins with.
const LIBRARY_SETS: &str = "library-";

/// The key of the favorites' set, which begins with [`LIBRARY_SETS`].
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
    /// Whether the library holds no font in it, installed or not. False when its members could not be read.
    empty: bool,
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
    /// Whether the library was read in full, so what is not here was removed from it. False for a missing, damaged or
    /// empty library, which can be back at the next look.
    whole: bool,
}

impl LibraryFonts {
    /// The filters of the font menu's Font Library dropdown: the favorites, the collections and the tags. One without
    /// an installed font is listed and can't be chosen. None without a library.
    pub(crate) fn family_sets(&self) -> impl Iterator<Item = FamilySet<'_>> {
        let favorites = self.favorites.iter().map(|families| filter(FAVORITES_SET, tl!("Library Favorites").into(), families, false));
        favorites.chain(mark_filters(&self.collections, tl!("Collections"))).chain(mark_filters(&self.tags, tl!("Tags")))
    }

    /// Removes the keys of this library's filters that it no longer has, such as a deleted collection's, from `keys`.
    /// The keys of other filters stay, and so does every key while the library is missing, damaged or empty.
    pub(crate) fn keep_known_sets(&self, keys: &mut Vec<String>) {
        if !self.whole {
            return;
        }
        let known = |key: &str| match key {
            FAVORITES_SET => self.favorites.is_some(),
            _ => self.collections.iter().chain(&self.tags).any(|mark| mark.key == key),
        };
        keys.retain(|key| !key.starts_with(LIBRARY_SETS) || known(key));
    }
}

/// The filters of `marks`, under the heading `section`.
fn mark_filters<'a>(marks: &'a [Mark], section: &'static str) -> impl Iterator<Item = FamilySet<'a>> {
    marks.iter().map(move |mark| {
        let name = if mark.name.is_empty() { tl!("Untitled").into() } else { Label::from(Arc::clone(&mark.name)) };
        filter(&mark.key, name, &mark.families, mark.empty).section(section).series(mark.color)
    })
}

/// The filter `key` of the Font Library dropdown over `families`. Without one it can't be chosen, and the reason says
/// whether the library holds no font in it (`empty`) or none that is installed.
fn filter<'a>(key: &'a str, name: Label, families: &'a [String], empty: bool) -> FamilySet<'a> {
    let set = FamilySet::new(key, name, families).menu(tl!("Font Library"));
    if !families.is_empty() {
        return set;
    }
    set.enabled(false).hint(if empty { tl!("It has no fonts") } else { tl!("None of its fonts are installed") })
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
            empty: families.is_empty(),
            families: owned(families),
        };
        (0..=u8::MAX).cycle().zip(marks.iter().enumerate()).map(mark).collect()
    };
    LibraryFonts { favorites: favorites.map(owned), collections: marks("collection", collections), tags: marks("tag", tags), whole: true }
}
