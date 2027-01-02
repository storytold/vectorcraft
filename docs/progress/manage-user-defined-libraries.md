# Manage User Defined libraries

Manage Libraries… in the Swatch, Brush, Symbol and Graphic Style Libraries menus lists the User Defined libraries of that kind. It opens, renames and deletes a library, shows its file in its folder, and imports a library file. The menu of a library panel has Rename Library…, Delete Library… and Show in Folder when the panel shows a User Defined library.

Each kind has a command to rename a library, one to delete it and one to copy a loaded library into the user library folder (`swatch.library.rename`, `swatch.library.delete` and `swatch.library.copyToUser` for swatches). They refuse a name that several libraries have and list the ids of those libraries. Open panels, panel settings, saved workspaces and the limits of the Color Guide and Recolor Artwork follow a renamed library and let go of a deleted one. They stay with their library when a batch of commands gives its former id to another one. An open Recolor Artwork dialog keeps its edited rows and its Undo Changes steps when its library is renamed.

Tests cover the four kinds: a rename and a deletion, a library that takes a former id, a copy by a name that several libraries have, names that are taken or that a file can't have, a file that changed, is gone or is read-only, the dialog, the panel menu and the next start of the app.
