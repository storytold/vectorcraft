# Custom Mojikumi sets

A document can hold named Mojikumi sets of its own, and the Paragraph panel's Mojikumi Set menu lists them after the built-in ones. `type.mojikumiSets.list` returns the sets and `type.mojikumiSets.set` replaces them in one undo step. A rule gives the minimum, desired and maximum space between two kinds of character, or at a line's start or end, in thousandths of an em, with a priority; a pair without a rule takes the spacing of the set's base preset.

Both composers measure a line as it is drawn: a break after a space leaves the space out, a hyphen takes the place of the space at the line's end, and a line that is aligned rather than spread closes its gaps when it was composed to fit that way. Native files keep the sets and each paragraph's choice. There is no settings dialog yet, and a file saved in another format without its native editing data does not carry the sets.
