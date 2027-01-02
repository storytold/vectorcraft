# Commands that need a path

View › Guides › Make Guides, Object › Shape › Convert to Shape, Make Fold Line, and the items of Object › Plug-ins ›
Path Precision Tools that change paths are dimmed while the selection holds no path, for example with only an image or a
type object selected. They give the reason "select a path". A path inside a selected group counts.

Contour, Mirror & Cut, Line Cut, Rectangle Cut and Convert Anchor Points are off in the same way. Convert Anchor Points
is also on for a blend, whose spine it converts. A guide path or a clipping path alone does not turn on Make Guides, Make
Fold Line or the three cuts. A selected guide that is part of a compound path counts as the whole compound path, because
these commands change it as one object. A command that takes `ids` goes by the objects given, and names an id that no
object has.
