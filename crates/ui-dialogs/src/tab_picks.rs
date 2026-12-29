//! The tab the user picks in a tab strip, read from what the strip reports for a pass.

use craft::ui::tabs::TabStripOutput;

use crate::panels::learn::picked;

/// The tab the user picked in a strip, on the strip or in the More tabs menu of a strip too narrow for its tabs;
/// `None` for the tab already `shown`.
pub fn picked_tab<K: PartialEq>(strip: TabStripOutput<K>, shown: Option<&K>) -> Option<K> {
    strip.picked.or_else(|| picked(strip.response.events)).filter(|key| Some(key) != shown)
}
