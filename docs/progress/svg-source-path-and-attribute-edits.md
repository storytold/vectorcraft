The SVG Source panel applies edits to ordinary path data, SVG IDs, and classes as one undo step.
`document.editSvgSource` requires the drawing's identity for drafts. Recorded edits use `{recorded}` by itself.
ID edits reject the reserved `vectorcraft-id-` prefix and changes that would break same-document fragment links.
A Layer Names export preserves explicit IDs that look like Unique export IDs when reopened.
A draft can assign up to 128 classes per object, each up to 256 bytes. SVG import keeps up to 128 distinct classes
per element. Synthetic text outlines have no editable path marker. Restoring the draft to the original source
cancels the pending edit and clears its error.
During Global Edit, the command refuses a draft or Action if propagation would overwrite an explicit path edit.
The command allows coordinate rounding to seven decimal places
and checks drafts and Actions for conflicts after geometry updates, including pixel alignment, Objects on Path placement, and connector routing.
Actions record SVG Source edits only when the document changes. Replay reapplies the submitted path geometry
before Global Edit and pixel alignment, including when pixel alignment restored the edited outline and a
matching object moved. Replay leaves the art unchanged and returns an error if an edited path or a path
changed by Global Edit in the recording differs from the recorded result at seven-decimal precision.
The 1 MiB limit applies to the current and resulting SVG projections. A held preview uses its resolved base
source when a selection change leaves the projection unchanged.
During Actions recording, if applying the draft leaves too little room to record the save, `document.save` returns
a recording limit error and leaves the applied draft in the document.
