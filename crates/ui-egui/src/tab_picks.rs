//! The tab the user picks in a tab strip, read from what the strip reports for a pass.

use craft::ui::tabs::TabStripOutput;

use crate::panels::learn::picked;

/// The tab the user picked in a strip, on the strip or in the More tabs menu of a strip too narrow for its tabs;
/// `None` for the tab already `shown`.
pub(crate) fn picked_tab<K: PartialEq>(strip: TabStripOutput<K>, shown: Option<&K>) -> Option<K> {
    strip.picked.or_else(|| picked(strip.response.events)).filter(|key| Some(key) != shown)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft::behavior::keyed;
    use craft::ui::contract::{Role, ShowCollection as _};
    use craft::ui::tabs::{Tab, TabKind, TabStrip};
    use vectorcraft_engine::Session;

    use super::picked_tab;
    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    const NAMES: [&str; 3] = ["First", "Second", "Third"];

    /// A pick on the strip or in the More tabs menu is the tab picked; a pick of the tab shown, which the menu lists
    /// too, is none.
    #[test]
    fn a_pick_is_a_tab_other_than_the_one_shown() {
        let picks = Rc::new(RefCell::new(vec![0_usize]));
        let made = Rc::clone(&picks);
        let mut panel = Panel::showing(VectorcraftApp::new(Session::new(), Default::default()), move |_, ui| {
            let keys = [0_usize, 1, 2];
            let source = keyed(&keys, |key: &usize| *key).with_text(|key| Cow::Borrowed(NAMES[*key]));
            let shown = made.borrow().last().copied();
            let mut strip = TabStrip::new("Pages").kind(TabKind::Text);
            if let Some(shown) = shown {
                strip = strip.shown(shown);
            }
            let out = strip.show_items(ui, &source, &mut |key, _| Tab::new(NAMES[*key]));
            made.borrow_mut().extend(picked_tab(out, shown.as_ref()));
        });
        panel.click_role("Second", Role::TAB);
        assert_eq!(*picks.borrow(), [0, 1], "a click on a tab picks it");
        panel.click_role("Second", Role::TAB);
        assert_eq!(*picks.borrow(), [0, 1], "a click on the tab shown picks nothing");
        panel.pick_hidden_tab("Third");
        assert_eq!(*picks.borrow(), [0, 1, 2], "the More tabs menu picks a tab that does not fit");
        panel.click("More tabs");
        panel.frame();
        panel.click_menu_item("Third");
        assert_eq!(*picks.borrow(), [0, 1, 2], "the menu's row of the tab shown picks nothing");
    }
}
