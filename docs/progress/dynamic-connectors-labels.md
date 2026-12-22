# Smart Connectors: a label on the line

- `connector.label` gives a connector one label, a centred point type object with a white backing fill (Convert to
  Shape > Rectangle on a fill below the characters). A double-click on a connector with the Selection tool makes it
  where it was clicked and edits it with the Type tool.
- The label's place is kept on the text object (`connector_label`: the connector, the fraction of the route's
  length, the offset from the line and where it was last put) and is restored in the same history step as any edit
  that changes the route. A label found away from where it was put has been moved by hand and takes that place.
- The label goes with its connector when the connector is deleted; a copy of the label alone is plain type; a label
  copied with its connector in a symbol or mask labels the copy.
- Not done: the label is not selected, moved or duplicated together with its connector by the Selection tool, and
  ordinary copy, paste and duplicate of a connector (which already drop the connector's links) do not bring the label.
