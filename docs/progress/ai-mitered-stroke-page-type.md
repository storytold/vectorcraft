# AI and EPS import of page type with a wide mitered stroke

When a file opens from its editing data, each piece of the page's type goes to the text object that holds at least half of the piece's box. That box was the visual one, which allows for mitered corners as long as the miter limit: a 19 pt stroke with a limit of 10 added 96 pt on every side. The text object with the same type in the same place held less than half of it, and the import noted that some of the page's type had no text object and was left out.

A piece is now matched by its type's own box, without its strokes. The plan test covers type with a wide mitered stroke that its text object holds, and the same type away from the text object, which is still noted.
