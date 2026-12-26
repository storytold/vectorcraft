# AI and EPS import of stacked copies the page draws in part along one line

Two short text objects either side of a mark are often stacked: the same words again in the same place in another paint. The page can draw some of the copies as pieces of type of their own and one of each as a single string with the gap in it. Every copy held the pieces of their own, so the line pass, which only looked at type that holds no piece, had none left for the string, and the import noted that some of the page's type had no text object.

The copies are now counted one-to-one with what the page draws where they draw. Copies take the words of such a line only when there are as many of them as the page draws there, each with a drawn copy in its own place. A copy missing from the layers keeps the note. A piece the page fills and strokes is one copy when a text object there is filled and stroked, else two. Where the page draws a copy in parts, joined to other type or in a place that isn't known, the count isn't known and the note stays too.

The tests cover copies in one place and a little apart, copies that differ in paint, a fill with its stroke drawn over it, a copy elsewhere on the page, copies drawn in parts, ligatures, and in each case layers with a copy too few.
