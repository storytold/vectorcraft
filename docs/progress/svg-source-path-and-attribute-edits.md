The SVG Source panel applies edits to ordinary path data, SVG IDs, and classes as one undo step.
`document.editSvgSource` requires the drawing's identity. During Global Edit, the command refuses a draft or Action if
propagation would overwrite an explicit path edit.
