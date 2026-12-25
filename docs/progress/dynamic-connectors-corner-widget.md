# Smart Connectors: a corner widget for rounded elbows, and routes as icons

- A selected rounded elbow shows one corner widget, a ring around a dot in the object's layer colour as a shape's
  corner widgets are, inside its first corner between legs long enough to hold it. Dragging it away from the corner
  or toward it sets the radius of all the connector's corners through `connector.set {radius}` as one undo step,
  down to 0 at the corner. The Corner Radius field in the Properties panel stays.
- A connector has one radius for all its corners, so there is one widget, not one per corner.
- The Route option in the Properties panel's Smart Connector and Smart Connector Tool sections is a row of four
  icons (Straight, Curved, Elbow, Rounded Elbow), each named by its route. The icons are new `dc-connector-*` files
  with rows in `ASSETS.md`.
- A connector's end and leg handles are outlined in `overlay.handle_fill`.
