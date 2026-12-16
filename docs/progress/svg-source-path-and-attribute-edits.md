The SVG Source panel applies edits to ordinary path data, SVG IDs, and classes as one undo step.
`document.editSvgSource` requires the drawing's identity. During Global Edit, the command refuses a draft or Action if
propagation would overwrite an explicit path edit. The command allows coordinate rounding to seven decimal places
and checks drafts and Actions for conflicts after geometry updates, including pixel alignment, Objects on Path placement, and connector routing.
Actions reapply the submitted path geometry before Global Edit and pixel alignment. Replay requires the resulting
paths to match the recording at seven-decimal precision. The 1 MiB limit applies to the current and resulting SVG
projections. A held preview uses its resolved base source when a selection change leaves the projection unchanged.
During Actions recording, if applying the draft leaves too little room to record the save, `document.save` returns
a recording limit error and leaves the applied draft in the document.
