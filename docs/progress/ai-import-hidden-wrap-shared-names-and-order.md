# Hidden wrap, shared color names and painting order in .ai and EPS files

What `.ai` and EPS files keep when they open from their editing data, or from their page with the layers of that data:

- A blend whose steps have text wrap options of their own stays as those steps over area type, also while the blend, the type, or a group or layer around them is hidden. Showing them again gives the wrap that the file has.
- Where a spot ink and a global process color share a name, art at a tint where both look the same is linked to the swatch that has the name. So is a gradient mesh point at a tint too low to show either of them. The warning on such tints also comes up where a local swatch has the name. Two colors that differ at 100% can round to one at a low tint, and art in the second one at such a tint has the warning that the two share a swatch. Where the palette's swatch of the name has another color than the art, the art is linked to the second swatch, which has its color.
- A path with a brush in a version 8 file has the tags of the group that the file keeps it in, after its own, and the name and URL of that group where it has none. A note tells of tags that an object has no room for, and it counts as a loss when the document would be written over the file. A state block after the brush's record sets the path's transparency.
- A group in a compound path that holds type and a plain group of paths gives those paths its effects in the order of the file, so a shadow after a rotation isn't turned. A group that holds nothing doesn't keep the effects around it from the whole compound path.
- The note that symbols, patterns and brush art past VectorCraft's limits were left out also covers symbols and brush art with a placed PDF past one of those limits. A file that opens from its page has the note also when it has no palette.
- A character or paragraph style with a stroke holds its stroke weight at its own scale, also where that weight comes from a Normal character or paragraph style and the type of the two is drawn at different scales.
- Where a group with a placed file comes in as the page's art, it takes neither what the effects of a live object draw nor art that another group can have. Effects of a fill or stroke that paints nothing draw nothing there.
- The art of a hidden layer of a file with several pages keeps its painting order when it goes on the file's layer. A sublayer of the PDF part whose art would change its place on the file's sublayer of its name stays a sublayer of its own.

Tests: `crates/eps-read/src/import/ai/tests.rs`, `crates/eps-read/src/import/ate.rs`, `crates/eps-read/src/import/native/build.rs`, `crates/eps-read/src/import/native/page_on_layers/pages.rs` and `crates/doc/src/text/tests.rs`.
