# Font Properties and shared Composite Fonts pickers

- The app's common font picker, Character picker and Dimension picker enable the shared Font Properties filters.
- Composite Fonts rows share the font menu's filter, favorite and preview preferences and refresh their document-family set.
- Picker preferences survive canceling the Composite Fonts definition draft, including closing and reopening before the next app pump.
- A family picked in a Composite Fonts row stays in the rows' Recent list while the dialog is open. OK adds the picked families that the fonts use to the app's recent fonts; Cancel adds none.
- Preference writes preserve unrelated newer fields and do not create a document edit or Undo step.
