# Smart Connectors: their own Contextual Task Bar, and no leg that runs out and back

- With only smart connectors selected, the Contextual Task Bar shows the connector's controls in place of a path's
  actions: the route as icons, a rounded elbow's corner radius, the start and end arrowhead lists the Stroke panel
  has, the weight, Dashed, Duplicate, the stroke's colour chip and Lock. Route and radius run `connector.set`; the
  rest run `stroke.set`.
- A double-click on a connector with the Selection tool no longer isolates it as a path.
- An elbow whose end has moved past one of its stored corners (its object moved) turns where it meets its next leg.
  The corner stays stored, so the route comes back when the object does.
- The Smart Connector tool shows the same bar while only smart connectors are selected, as after it draws one. With
  other art selected the tool has no bar.
