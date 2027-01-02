# vectorcraft-freehand

A bounded Rust reader for Macromedia / Aldus FreeHand drawings (`.fh*`) and FreeHand templates
(`.ft*`), product versions 8 through 11. It reads the AGD container, the record list and the part
of the document model listed below, and hands the engine pages and paths in y-down points at 72
per inch, with every transform composed. It does not write FreeHand files.

## What is imported

| FreeHand | VectorCraft |
|---|---|
| Pages (`VMpObj` on the document `pages` list), or the trailer page size when no page is stored | artboards, keeping their relative positions |
| Layers, back to front. Visibility 3 is shown | layers. Any other visibility is hidden, and still holds its objects. The file has no documented lock bit, so layers are not locked |
| Groups, including a group whose child list is empty, and their transforms | groups. Transforms are baked into absolute coordinates |
| Clip groups whose first child is a path or compound path | clip groups. The shape keeps its own fill under the art inside it and its own stroke over that art. A shape with nothing left inside, or only empty groups, opens as a path or compound path with its paint |
| Composite paths | compound paths (even-odd when a child says so). The paths of a composite path inside another join the outer compound path |
| Paths (cubic nodes, closed, even-odd) | paths |
| Rectangles, including a corner radius, ovals (full ellipses; version 11 arcs as polylines), polygons and stars | closed paths |
| Solid fills and strokes, dash patterns | solid paints and dash arrays. Caps stay butt and joins stay miter: the file stores a miter-like number and a 4-byte tail, and neither is a confirmed cap or join |
| Arrowheads (`ArrowPath` kinds 1 and 5) at either end of a stroke | custom arrowheads in the color of the stroke. The line keeps its full length, and the head's own origin sits on the end of the line. One unit of the art is drawn 4 line widths long, which is an estimate, so a warning says that the size can differ a little |
| Linear gradients (`TaperedFillX` with a stop list) and radial gradients (`RadialFillX`) | linear and radial gradients, when a shown object uses them |
| Tile fills (`TileFill`) | pattern fills, with a pattern swatch for each tile. The tile is the box of the art's outlines without the width of its strokes. Its lower left corner goes to the origin, then the fill's scale, turn, offset and transform apply. Where the art leaves the tile empty, the shape is clear |
| Text blocks (`TextColumn`, `TextInPath`) | text, best effort: string, font name, size, box, orientation, scale and colour. A box as wide as the only line in it opens as type at a point, on the stored baseline of that line, because such a box is too low for the lines of many fonts. A box with any other text keeps its frame |
| Shapes in a line of text (character `F005`, property `0x16C9` of its character style) | graphics in the line, in a box or on a path, at the size and with the room that the type size gives them. Shapes that are the same share one symbol, unless their tile fills or images are stored more than once |
| Text on a path (`TFOnPath`) | type on a path, from the start of the path its property `0x13D1` names, with the same text attributes. The path is taken through the text's own transform |
| Blends of two objects (`NewBlend`) or two groups (`MultiBlend`) with 1 to 1000 evenly spaced steps | live blends with that number of steps. The file does not store the art of the steps. VectorCraft draws them by its own rules, so a step can differ from the one FreeHand draws. As in a new VectorCraft blend, translucent steps do not show through each other |
| Art in a perspective envelope (`PerspectiveEnvelope`) | plain paths, projected so that the corners of the art's box are at the four corners of the envelope. Text stays text, images stay images, and gradients and tile fills stay what they are. Each is slanted and scaled by the projection at the center of its box, with a warning when that is not exact |
| Symbol instances | the symbol's artwork, with the instance matrix |
| Placed images whose file the drawing only names (`ImageImport` with a `FileDescriptor`) | linked images in the same place. The file is looked for at its stored path, unless that path is on another computer, and by its name in the drawing's folder. A file that is not found shows a see-through placeholder, a frame with a cross, and is listed as a missing link, which can be relinked. A shape with such an image inside keeps its own fill under it. A file with black-and-white or gray pixels takes the color and the see-through white the drawing gives it once it is read. A gray file with an alpha channel takes only black or white. It leaves off any other color with a warning and then shows the picture in black when its white is see-through, or keeps its own look when its white is solid. A color file keeps its own colors. Files with a palette of grays and gray PSDs have pixels stored in RGB. They keep their own look, with a warning when see-through white, a spot color, or a color other than black is left off. As for any linked image, a photo's orientation tag turns it |
| Placed images whose file is stored in the drawing (`ImageImport`) | embedded images, with their size, scale, rotation, skew and reflection. A black-and-white or gray picture takes the color the drawing gives it, black included, and Fill can change it. Its white is see-through when the lowest bit of the 16-bit number after the picture's size (Transparent) is set, and solid otherwise. A see-through picture without a color is black. A color other than black or white is left off, with a warning, when the picture has an alpha channel. An animated picture with a palette of grays keeps its file and its own look, with a warning when the drawing gives it a color other than black or a see-through white. Other pictures keep their own colors. A photo's orientation tag does not turn it in its box, which is VectorCraft's own rule |

Y-up page space is flipped so each page's top-left is the artboard's origin.

## Not imported

These are skipped or approximated. Each kind is named once in the warnings, with a count.

Files with text effects (`TextEffs`) are refused, because the size of that record is not confirmed.
A contour gradient is read from a FreeHand 10 file as `ContourFill` (24 bytes) and from a version
11 file as `NewContourFill` (36 bytes). A file with either record in another version is refused.
Placed images are left out when the drawing neither holds nor names their file, when they have no size, or when
the file in the drawing is damaged or in a format VectorCraft does not read. A shape with such an image inside shows
its own fill and stroke. Placed Flash movies (`SwfImport`) are left out. A tile fill is left unfilled, with a
warning, when its art is missing, draws nothing or has no size, when its scale is not above 0, when
it is inside its own art or nested past the depth limit, or when the drawing already has 10,000 patterns for each 8 MB of its file. Tile fills nested more
than 4 deep show the innermost ones in one color, with a warning. A tile that is turned, or that fills a
shape with a transform of its own or in a group or symbol with one, opens with a warning (see Provenance). So does one with text in
it, whose size comes from the text's frame. Text on a path that has no usable path and no stored
place is left out of a tile, with a warning. Art left out of a tile does not change a blend or a
perspective envelope around a shape filled with it. Pattern
fills and pattern strokes become their solid colour. Procedure (custom) paints and PostScript
paints become a solid colour. Lens fills become a flat colour (or nothing, for magnify and
invert). Conic gradients become linear. Contour gradients become radial, with the
color of the outline on the outside and the color of the middle at the center. Tapered gradients
without a stop list become linear. A content fill (the `contents` property, a drawing pasted
inside a shape) becomes a clip group: the shape clips that drawing and keeps its own fill under it
and its own stroke over it. When the referenced art is missing or empty, the shape stays and a
warning is recorded. A zero id is no paint. A blend opens as the objects it blends, without its steps and with a warning,
when it has more than two objects, when its objects are not made of the same paths, compound paths
and groups in the same order, when a compound path has more subpaths in one object than in the
other, when an object holds text, an image or a blend, when a part of an object was left out or has
nothing to draw (a path with one point, a shape without a size, text without letters) and the rest
was kept, when its first or last step is not spaced like the others, when it has more than
1000 steps, when it is nested deeper than a VectorCraft document allows, or when its steps are past
the safety limit.
Arrowheads drawn as an outline (`ArrowPath` kinds 2 and 6) are left off, because an arrowhead in
VectorCraft is a filled shape. So are heads of an unknown kind, heads larger than 64 line widths
and heads of more than 4096 points. A head that is left off does not count toward the steps of a blend.
Heads are drawn no smaller than on a line of 0.25 pt, with a warning, and a head whose outline
crosses itself is filled whole. Heads take their size and direction from the finished line, as the
stroke's width does, so a group, a symbol or a perspective envelope that scales or mirrors a line
does not scale or mirror them.
A closed path has no arrowheads. A compound path has them only at the start of its first path and at
the end of its last, with a warning. Brushes, other envelopes (`Envelope`), extrusion, shadows,
glows and other filters are not applied. Guides are not drawn.
In a perspective envelope, strokes keep one width, and the steps of a blend are spaced evenly
between its projected objects. A blend opens without its steps when a part of an object was left
out or has nothing to draw, or when its two objects hold envelopes that cut curves in pieces. A clip group is
measured by its clipping path, also when nothing is left in it and there is other art in the
envelope. A path that reaches too far outside the envelope to be projected is
left out whole, also when a clipping path would hide that part. A radial gradient is drawn in circles,
also when the envelope stretches or slants it. A fill or stroke of the envelope
itself is not drawn. When some of the art was left out, has nothing to draw, or is text on a path or
without a stored size, the art can be too large. An envelope with bent sides, or with more than four
nodes, is drawn from its four corners. Art stays as it was drawn when its box has no area, or when
the four corners do not go around a convex shape. Each of these cases gives a warning.
Text on a path is laid out again from the start of its path with its baseline on the path, and a
warning says so. The letter positions the file stores and the other placement properties of
`TFOnPath` are not used, and letters past the end of the path are hidden. In the one FreeHand 9
file that was checked, both texts start at the first point of the path, and their letters stand on
the left of its direction. Several lines of text on one path are joined into one line, with a
warning. The path itself is not drawn. When the record names no path, names a shape that is not a
plain path, or names a path with no length, the text is placed at the frame the record stores,
and a missing left or top counts as 0. A record with neither a left nor a top is placed at the
top left of the first page. Both cases give a warning. A clip group in a perspective envelope or a
content fill still clips the text it holds there. Text that goes to the top left of the page is
not part of a content fill that holds it: a shape filled with nothing else keeps its own fill, and
the text is left out. When the fill is drawn, the shape does not clip that text.
A shape in a line of text is left out, with a warning, when its record is missing or is not a group,
when it has no width, height or art, when it holds text of its own, or when it would be drawn more
than 100 times the type size in height or more than 1000 times the type size in width or horizontal
offset. Its `F005` character never opens as a letter. A shape whose art starts left of its place,
or more than one em to its right, is moved, with a warning when it moves by more than a hundredth
of the type size. Room past the tracking limits is changed with a warning. A shape stands on the
baseline in the font the text opens in; like other graphics in a line, it moves by
half the difference of the cap heights when the font is changed or loaded later. The
kerning a text stores is not applied.
`PathTextLineInfo`, stored for text on a path, is skipped by its row count, 6 bytes and 8 for each
row, in every version. The files that were checked all store five rows, 46 bytes.
A file whose layers cannot be found opens with empty pages and a warning.
Records that no layer reaches (unused swatches, a symbol master that is never instanced) are
not drawn. A record whose size is not known refuses the file instead of guessing.

## Versions

VectorCraft reads FreeHand 8, 9, 10 and 11 (MX). Those are the versions whose record sizes
are known: `AGD3` is 8, `AGD4` is 9, `AGD5` is 10 and `AGD6` is 11. FreeHand 10
and 11 also put `FreeHand10` or `FreeHand11` in the first 24 bytes; when that text and an `AGD`
digit disagree, the digit chooses the layout. Version 8 stores the record stream raw and uses
the version-8 sizes (dictionary tail, transforms, block, list padding, colour tails). Versions
9–11 zlib-compress that stream.

Anything else that is still FreeHand is refused. That covers
FreeHand 1 (`acf3`), 2 (`FHD2`), 3 (`FH31`), 4 and 5 (`AGD1`), 7 (`AGD2`), the `AGD0` digit, and
files that begin `ALDUS LZW`. The error names the version and says VectorCraft opens FreeHand 8
to MX (11). A `FreeHand10` or `FreeHand11` text with no `AGD` header is recognised and reported
as cut off in the header. The optional `0x1C` chunk wrapper is followed until the `AGD` header.

A drawing in a MacBinary file (a 128-byte header, the data fork, then the resource fork) opens
from its data fork. The header must be valid: bytes 0, 74 and 82 are zero, the name has 1 to 63
bytes, the data fork is not empty, and the MacBinary II checksum matches or, in a MacBinary I
file, everything from byte 99 on is zero. The drawing or its chunk wrapper must start right after
the header. The resource fork is not read. A `FreeHand10` or `FreeHand11` text in the header's
file name does not make a file FreeHand, even when the checksum or the length is wrong.

When a PICT frame is also present, the engine tries FreeHand first only for a supported
block with a dictionary and a nonempty record list. If decoding fails, it tries the PICT frame, except
after an error about the memory. Open and Place report the format that actually loaded.
Where a file is one chunk, while acquiring a file, the engine stops at the first byte past the input limit if a supported
FreeHand block, dictionary or type list is still incomplete. A PICT frame alone
cannot justify reading the remaining bytes in that case.

`read` takes a whole file in memory. `read_parts` takes the first bytes of a file and a function that
reads the file from an offset on, and decompresses the record stream as it reads it, so the compressed
file is not held beside the records. When the `AGD` header is not in the first bytes, `read_parts` reads
the whole file. Both take the same limits and give the same drawing. A file on disk that cannot be read
any further ends `read_parts` with the text of the reader's error.

## Errors

A file that is damaged, unsupported or past a limit returns one of these sentences, with no record
index and no decompressor diagnostic:

* `the FreeHand file is empty`
* `the FreeHand file is cut off in the header`
* `not a FreeHand file`
* `the FreeHand file is cut off in its compressed data`
* `the FreeHand file's compressed data is damaged`
* `the FreeHand file is cut off in the dictionary`
* `the FreeHand file is cut off in the record list`
* `the FreeHand file is cut off in a record`
* `the FreeHand file claims more records than can be read`
* `the FreeHand file claims a dictionary larger than can be read`
* `the FreeHand file claims more path nodes than can be read`
* `the FreeHand file claims more list entries than can be read`
* `a FreeHand record id points past the end of the file`
* `the FreeHand file decompresses past the safety limit`
* `the FreeHand file's data block runs past the end of the file`
* `the FreeHand file is larger than can be read`
* `there isn't enough memory to read the file`
* `the FreeHand file claims more objects than can be read`
* `the FreeHand file claims more path geometry than can be read`
* `the FreeHand file claims more entries than can be read`
* `the FreeHand file has a record whose size is not known`
* `the FreeHand file has text effects, which cannot be read`
* `the FreeHand file has a contour gradient, which cannot be read from this FreeHand version`
* `unsupported FreeHand version {n}: VectorCraft opens FreeHand 8 to MX (11); open it in a newer FreeHand and save, or export it as EPS, PDF or AI`

The dictionary count and the list and node counts are 16-bit, so the largest claim they can
make is 65535. A record count is 32-bit. A record id up to `0xFF00` is a u16. A larger one is a
negative 32-bit number: `0xFF00` minus the id. Its first word is `0xFFFF` for the ids up to
`0x1FF00`, `0xFFFE` for the next 65536, and so on. A first word below `0xFFFF` is read that way
only in a file with enough records to need it. An escaped id that lands
past the record list is refused. A plain 16-bit slot that is not an id, such as a block field,
is not.

## Provenance and clean-room

FreeHand has no file-format specification we can use. The initial reader was built from a
written description of the format. Later FreeHand 8, 9, 10 and MX compatibility adjustments were
checked by inspecting existing files locally. All fixtures checked into this repository are synthetic.

* **No FreeHand or Adobe software.** FreeHand and Adobe applications were never downloaded,
  installed, run, scripted or disassembled to develop the reader. The checked-in tests use
  synthetic files built by the `synth` feature.
* **A written description, produced in a separate step.** The container and record layout was
  learned from a written description produced in a separate step from libfreehand (MPL-2.0,
  LibreOffice/DLP, <https://git.libreoffice.org/libfreehand> at
  `85ac573dae4dd4569dc4ad2e12b3a4b80fb4a5c2`) and re-described in our own words before this Rust
  was written. No code was translated or copied.
* **Checked locally, not committed.** The reader was checked against FreeHand 9 and 10 files and a
  collection of MX files their owners supplied for local testing. The record sizes of version 8 were
  checked against 129 version 8 drawings, one of them copied as clipboard data, and all of them open.
  Those files are not in this repository.
* **Record sizes in version 8.** A version 8 file lists the fields of each record type it uses, so the
  sizes below come from the files. They differ from the reference:
  * `ElemPropLst` and `StylePropLst` start with the number of pairs there is room for, then the number
    of pairs, as in version 9.
  * A `LinePat` with no dashes is 10 bytes.
  * `Color6` and `TintColor6` have 4 bytes for each ink amount. The base color of `TintColor6` is at
    byte 14 in versions 8 and 9, and at byte 16 from version 10. The drawings of every version that
    were checked have 3, 4 or 7 amounts in a `Color6` and 4 in a `TintColor6`.
  * A row of `PathTextLineInfo` is four 2-byte numbers.
  * `Block` is 11 ids and 16 bytes.
  * The rows that `Paragraph`, `MDict`, `LineTable` and the lists have room for and do not use are
    stored, and are skipped. No `Paragraph` or `MDict` with unused rows was available to check.
* **MacBinary files.** The header is a public format, and nothing about it is specific to
  FreeHand. It was checked against 16 MX files stored with MacBinary II headers. No drawing with a
  MacBinary I header was available to check.
* **Placed images.** The record layout, version 8 included, is in the same reference. It was
  checked against placed bitmaps in FreeHand 9, 10 and MX files. Version 8 drawings with placed
  images open, but the place of the pictures was not checked.
* **The box of a placed image.** The four numbers after the transform are the left, the bottom, the
  width and the height, in points before the transform (`Image::size` has the last two). For a color or
  gray picture that is the whole picture at the resolution of its file. For a black-and-white (1-bit)
  picture it can be the bounds of the black dots, without the white border around them. In the drawings
  checked it was the bounds for the TIFF files of FreeHand 9 and MX, and the whole picture for those of
  FreeHand 10. The record does not say which one it is, so `vectorcraft-import` compares the size of the
  box in pixels with both. The box of one picture was as high as its dots and 7 pixels wider. The
  dots began and ended on the first bit of a byte, and the box is taken to reach the end of the last
  byte. A box that fits neither, or a file without a resolution, holds the whole picture. A linked picture
  always fills its box whole.
* **Paint of clipping shapes.** The first child of a `ClipGroup` has a style of its own. In version 8,
  9, 10 and MX drawings with a fill or a stroke there, the art inside leaves gaps that only that
  fill covers. The preview picture stored in a version 8 drawing shows both the fill and the whole
  stroke. No drawing with a `contents` property was available to check. That the fill stays there
  too comes from a public tutorial for FreeHand MX
  (<https://www.adobe.com/support/freehand/learning/fhmx_tutorial02/fhmx_tutorial0211.html>), where
  the art pasted inside a shape is its Contents property, listed beside its fill. The order of
  that list is not read: the fill always goes under the art and the stroke over it.
* **Linked images.** The reference gives the sizes in the `FileDescriptor` record and does not say what its
  text holds. Read from stored records, it is the name of a platform and the full path, each ended by a zero. The first id is the file name in Unicode. The path is used only when it is
  plain ASCII and ends in that name, because its code page is not stored.
* **Blends of groups.** The reference gives `MultiBlend` no parent id and does not say what its
  lists hold. Both come from a FreeHand 9 file with two such blends: the parent is the layer they
  are on, and the record after each blend lines up only with that id. In those blends and in the
  69 `NewBlend` records of two more FreeHand 9 files and a FreeHand 10 file, the last two lists
  repeat the paths of the first and the last object, with the same boxes and paint. Version 8 drawings
  with `NewBlend` records open. No version 8 file with a `MultiBlend` and no MX file with a blend was
  available to check.
* **Tile fills.** The size of the record, its fields and the place of the tile come from inspecting real
  drawings of versions 3 to 11 that are not in this repository. The two numbers after the art were 0 in all
  of them; another value gives a warning. The counterclockwise turn rests on one drawing, whose
  preview picture supports it but is too coarse to prove it. The offset rests on one other drawing.
  No drawing had both on a shown object, so applying the turn before the offset is this reader's
  choice. In the version 8 to 11 drawings no shown object with a tile fill had a transform of its
  own or was in a transformed group. This reader applies the transforms of the groups to the tile and
  leaves out the shape's own. Both cases give a warning.
* **Arrowheads.** The reference gives the size of `ArrowPath` and does not say how its art is
  placed. That comes from real drawings: the art points along +x and its 0, 0 is the end of the
  line. The line ends that could be measured put one unit of art at 3.5 to 4 line widths. Kinds 1
  and 2 store the same shapes as kinds 5 and 6, twelve times larger.
* **Shapes in text.** The layout comes from FreeHand 9 drawings with shapes in text in boxes and on
  paths. The character style names a holder with the group of the shape, a width (`0x1774`) and a
  height (`0x177C`). The transform of the group puts the lower left corner of the art at 0, 0, on the
  baseline. The stored height is 4/3 of the height of the art, and the art is drawn at the type size
  divided by it. The stored width, at the same scale, is how far the text moves on. The stored widths of
  the lines agree with that. No drawing of another version with a shape in text was available to
  check.
* **The line of a text box.** The first row of `LineTable` starts with the left end of the baseline and
  the width of the line, then the first character and the number of characters with the end of the
  paragraph. In every text box of the same drawings the width is that of the box, and the baseline
  is 0.8 of the largest type size below its top, except where the size was changed after the line was
  stored.
* **Steps of blends.** The reference does not describe the bytes after the lists. In all 71 of
  those blends they start with a number, four zero bytes, and two percentages in 16.16 fixed point.
  The percentages are where the first and the last of that many evenly spaced steps sit. That
  holds for each of the six numbers in the files: 1, 6, 13, 18, 20 and 25. The number is used only
  when the percentages agree with it. Every blend that was checked has evenly spaced steps between
  two paths, or between two groups with the same number of paths.
* **Perspective envelopes.** The reference gives the size of the record and does not say what its
  fields mean. They come from 108 records in FreeHand 9 and 10 files, which all have four nodes.
  The 47 envelopes that four of those files draw have straight sides and no paint of their own. The
  projection was compared with a picture stored in one of the FreeHand 10 files. The art's box is
  measured without stroke widths, and no file shows whether FreeHand counts them. Four bytes of the
  record are skipped, because their meaning is not known. No version 8 or MX file with a
  perspective envelope was available to check.

## Validation

* Unit tests on the synthetic files, including an empty group, a content fill, a hidden layer,
  each supported version, each refused version, a symbol that contains itself, and groups nested
  past the depth cap. The gradient test builds its own MX records with the synthetic
  drawing helpers. It checks a rotated or reflected group and a mirrored symbol that
  reuses the group, including an off-centre fill on a non-square rectangle.
* Synthetic files with shapes in a text in a box and on a path, in each supported version, and with each
  kind of damage that leaves a shape out.
* Property tests of random bytes and of mutations of a synthetic file.
* `crates/engine/tests/import_fuzz.rs` mutates a synthetic file and checks that whatever opens also
  renders and exports. A file with groups nested 10_000 deep, and a file with a record cycle,
  are opened on a 1 MB stack: they open within the depth cap, or the reader refuses them, and
  neither overflows.
* `fuzz/` has `cargo-fuzz` targets. `read` feeds arbitrary bytes to `is_freehand` and `read`.
  `synth` builds a FreeHand 8–11 file from the input (counts, ids, matrices, truncation) and
  reads it. Build and smoke them from the harness crate (libFuzzer, nightly):

  ```sh
  cd crates/freehand/fuzz
  # cargo-fuzz 0.13 does not accept -j. Cap the inner cargo build with CARGO_BUILD_JOBS.
  CARGO_BUILD_JOBS=6 cargo +nightly fuzz build
  cargo +nightly fuzz run read -- -max_total_time=60 -rss_limit_mb=2048 -timeout=10
  cargo +nightly fuzz run synth -- -max_total_time=60 -rss_limit_mb=2048 -timeout=10
  ```

  Run the seed command from the repository root. `cargo run -p vectorcraft-freehand --features synth --example write_fuzz_seeds -- /path`
  writes the synthetic fixtures into that directory. Use them in `crates/freehand/fuzz/corpus/read`. The `synth` target takes selector bytes as input.

## Safety limits

The limits below hold for each chunk of 8 MB of a file (`CHUNK_BYTES`, `Limits::for_chunks`), so a file of
several chunks may have each total once for each of them, and a file has no limit of its own. The number of
dictionary names, the length of a string and the nesting depth do not grow. The web build reads every file as one
chunk, and so does the engine where the free memory is not known.

The record stream, the records and the built drawing each take up to 2 GiB before they ask for more memory
(`Limits::unasked`, `Limits::more_memory`). The engine then answers from the memory that is free, and asks from
the first byte for a file past the input limit of one chunk. A drawing that needs more ends
with an error that says so.

These are the limits of one chunk. Every size is checked before it is allocated (`Limits`): 512 MiB of input, 256 MiB decompressed,
1_000_000 records, 8_192 dictionary names, 16_000_000 cumulative list and property entries, 8_000_000 path nodes,
8_000_000 cubic segments of built path geometry, 2_000_000 visits of objects while the drawing is built, strings of at most 1_048_576 bytes. The
inflated stream is capped before it grows. A large file may pass 256 MiB decompressed, up to 32
times its compressed size and at most 2 GiB. A file may have at most one node and one
segment for each of its bytes, or 2_000_000 when that is more. The web build and 32-bit builds
start from 64 MiB of input, 256 MiB decompressed, 2_000_000 path nodes and 2_000_000 segments. Memory grows with the bytes that are really there, and
the pieces of stored pictures are read in place instead of being copied, except in version 8, whose
stream is not compressed. A child list spends its length from the object
budget before it is walked, including a zero id and an entry the cycle or depth check then
skips. Each inherited or nested style visit spends one unit, and attribute lists spend
their length before traversal. Local text frames, font properties and graphic style pairs
are decoded once per source record. Each instance keeps its transform and overrides.
Arrowheads have a budget of their own, as large as the geometry budget, and each stroke that shows
one spends its segments. The nodes of arrowhead art are counted apart from those of paths, with the same
limit. A head past either limit is left off with a warning.
A compound path's children spend the same object budget and the same geometry budget
as any other path, before their points are allocated. The art in perspective envelopes has object,
segment and attribute byte budgets of its own, each a quarter of that of the other art. An envelope
that needs more than is left of them is left out with its text, with a warning. The nodes of its outline do not
count in the node limit. A curve in a perspective envelope is cut in
at most 64 pieces. One that needs more is approximated, with a warning. The added pieces have an
allowance as large as the segment limit. When it is spent, curves are not cut further, with a warning. Each
envelope also counts the objects, subpaths and segments of its art. Together the envelopes may
project twice as many as the object and segment limits allow. The art of an envelope past that is
left out, with a warning. The blends of one drawing may make 100_000 steps in all. Their art has an
allowance as large as the segment limit.
Each step counts its objects, the subpaths, segments, gradient stops, dash lengths and arrowhead
segments of the two objects it goes between, and the work of giving two paths the same number of segments and of
choosing where two closed ones start. Layer names, gradient stops and dash arrays share an additional attribute byte budget of 256 MiB. The text budget covers expanded text,
run metadata, storage needed to resolve UTF-16 offsets, and the name and path of the file of each
linked image. A spent budget keeps the runs already read. A shape in a line of text is built once for each holder and spends the same
budgets as other art. Each place it stands in spends text budget and counts its art against an
allowance as large as the segment limit. Shapes past that allowance are left out with a warning.
The files of placed images share 256 MiB when they are joined from their pieces, or the
size of all the pieces stored in the drawing when that is larger. A
file that several images show is joined once. A picture stored more than once with the same bytes is
kept once; finding the copies compares at most 2 GiB. An image whose joined file cannot be
allocated is left out with a warning. The engine decodes each file once, embeds a PNG, JPEG, GIF or WebP file that
is not turned without copying it, and the images of
one drawing share an allowance of decoded pixels (`IMAGE_BYTES`). An image past either budget is
left out with a warning. So is one too large to be drawn at any size, and one that is drawn at a reduced
size but whose pixels cannot be read.
Record-graph cycles,
a symbol whose art contains that symbol, style chains and group nesting stop at 64 levels in
this crate; the engine then merges anything past its own document depth, the same way it does
for the other importers. A non-finite coordinate or matrix is left out or replaced with the
identity, with a warning. Malformed input returns an `Error`. The crate has no panics outside
tests.
