# Invert the colors under selected text

Preferences › Type › Invert Colors Under Selected Text (off by default, VectorCraft's own) highlights text selected with a Type tool by inverting the colors under it, instead of the blue tint. A light line with a dark halo uses the theme's overlay colors to outline the selection, keeping it visible over middle gray, which inverts to nearly the same gray. Overlapping parts of a selection, as with tight leading or warped type, are inverted once.

The desktop app inverts in windows drawn with wgpu, and the browser app on WebGPU and WebGL2. A window with an sRGB surface or drawn with the OpenGL renderer keeps the tint. A selection also keeps the tint if it is too complex to cut into parts that do not overlap within the frame's work limit, such as several hundred parts that all overlap each other. `prefs.set invertTextSelection` sets the preference.

Tests cover the default and the saved value, the area and the outline of overlapping, touching, repeated, rotated and warped quads, quads off the canvas or without an area, the tint with the preference off or no wgpu window, and the inverted pixels. Headline scores remain unchanged.
