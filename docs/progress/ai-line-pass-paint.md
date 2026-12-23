# AI and EPS import: a line the page draws as one piece is matched by its paint

The line pass gives a line the page draws as one piece to the text objects along it by their words and places. It didn't compare paint, so a text object that is only stroked took a word the page fills, and type with no text object went without its note.

Each word now needs a text object that can draw it as the page does: filled, stroked or both. A filled text object with a stroked one over it still takes a line that is filled and stroked, through the pass that counts copies.
