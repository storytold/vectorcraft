# Export: symbols nested to the deepest legal level take less stack

Exports to SVG, PDF, EPS, DXF, EMF and WMF first turn live effects into paths and place the symbols whose art has effects. That step calls itself for each object around another one, down to 128 levels. In a debug build it kept about 15 KB of stack for each level, so the deepest document that can be drawn took about 1.9 MB. The main thread has 1 MB on Windows, and a test's thread has 2 MB.

Each level now takes about 3 KB, and that document about 0.5 MB. The functions that every level goes through no longer hold the art that only some objects make: that art is made in functions that have ended, or are entered once, when the level below starts. What is written does not change.

A test places the deepest document on a thread with 1 MB, with plain groups, groups that have a fill, opacity masks, and instances with an effect of their own.
