# Compound paths, arrowheads and notes in opened .ai and EPS files

- The shadow or other effect of a group that holds all the paths of a compound path goes to the compound path, also when empty groups lie beside that group. Clipping paths of one group that are joined into one keep their own fills below the fills that the file draws apart from them.
- Linked type used as a mask keeps the Crop Marks of its frames.
- Fills, strokes and objects that are hidden or at 0% opacity don't decide where the arrowheads of a path sit. When the file's drawn look fits both placements and a head moves by 0.2 point or more between them, also one on a copy with wider strokes, the drawn look stays. Art with a partly transparent gradient isn't read as an arrowhead.
- A gradient stop that names both a swatch which isn't global and a process color of a mesh is a tint of its own CMYK color, also when a style of type in the file has a spot ink of that name.
- When the group around the glyphs of a string in an EPS file would pass what a file may draw, the glyphs stay without the group. A composed letter, such as é, is drawn as outlines when its letter and its mark are shown in a fallback font, unless the font of the file lacks a letter that it needs to compose them.
- Notes on compound paths in an opacity mask appear only when the mask is enabled.
- There is no note for the character codes of hidden type in older files, for tab stops that only another paragraph has, for a font name that is cut but still finds its installed font, or for glyphs that clip on a null device.
- A note says when a symbol instance's fill of type and its frame is left out because the type overprints, and when the drawn look of a brush stays in an object that opens live.
- The miter tips of a brushed stroke on a graph's axis line are measured for each subpath as the brush draws it. A series keeps one gradient highlight inside its marks only when every mark has its own inside.
