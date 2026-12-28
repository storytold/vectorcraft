# Mojikumi Settings dialog

Type › Mojikumi Settings…, with the East Asian options, edits the document's custom Mojikumi sets (#8593). The Paragraph panel's Mojikumi Set opens it too, from the last row of its menu. New makes a set from a preset or from another set, Duplicate Set copies the picked one, and a set can be renamed and deleted.

A table lists the kinds of character pairs: marks at a line's end, an opening bracket and text at a line's start, marks inside a line, and Japanese text next to Latin letters and digits. A row shows the minimum, desired and maximum space in percent of an em and the priority, and the fields under the table edit all of its pairs together. A row is blank when its pairs have different spacing or the preset has no range for them. A pair with a rule that no row covers has a row of its own. Use Preset Spacing removes the rules of the row, and Preset for Other Pairs chooses the preset that spaces the pairs without a rule.

OK applies every change as one undo step. It is refused when the document's Mojikumi sets changed, or the document was reverted, while the dialog was open. Import… and Export… read and write [`.mjk` files](type-mojikumi-mjk-files.md).
