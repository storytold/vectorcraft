# Font library collections, tags and favorites in the font menu

- When the user has a font library, every font menu has a Font Library dropdown among its filters. It lists Library Favorites, then the library's collections and tags under their headings, each with its color. Choosing one lists only its installed families, and the choice works together with the other filters.
- A library of more than a dozen entries gets a search field in the dropdown.
- A favorite, collection or tag entry with no installed font is listed and can't be chosen.
- VectorCraft reads the library and never writes it. The font menu's own stars stay separate from the library's favorites.
- The library is read on a thread of its own, starting with the first font menu shown. It is checked again at most every two seconds while the app draws, and when the app becomes the active one, so changes show without a restart. An open font menu follows them by itself, also in a panel or a document in a window of its own.
- With no library, an empty one or one that can't be read, the font menu has no Font Library dropdown and shows no message. The web build reads no library.
