# Smart Connectors: second review

- A label goes with its connector into a group and a symbol (Group, New Symbol, Redefine Symbol, Duplicate Linked)
  and is hidden with it. Before, New Symbol deleted the label and Hide left it showing.
- An automatic end and an end on an outline are resolved in the art of symbols, in opacity masks and in art that is
  expanded as they are on the layers: at a side, or at the place on the outline, not at the object's center.
- An end on an outline keeps its place when the shape's outline gets other segments: rounded corners, an added or
  deleted anchor, Reverse Path Direction.
- With the Smart Connector tool, a press on an attached end starts another connector from that port. The end is moved
  with Cmd (Ctrl) held, or with a selection tool.
- A stroke set after the followed connector was last selected is the next connector's look.
- Route Around Shapes starts off in the tool, as `around` does in `connector.create`. A shape that a Shaper Group
  does not show is not gone around.
- The Selection tool does not scale or rotate a selection of only connectors by the bounding box it does not show.
- An edit of Corner Radius in the Properties panel or the Contextual Task Bar is one undo step, and Escape puts the
  radius back.
- An elbow with free ends that was turned or flipped is read from the line it is drawn with, also when it keeps
  waypoints that are not its corners, and a change of its radius or its kind of elbow keeps its legs. After a turn
  by an angle that is not a quarter its legs show no dots: they are neither level nor upright.
- `connector.set` changes a route or a radius while the ends meet.
- A label stays centered on its place when its type size or its lines change.
- A press on an end comes before the middle of another selected connector's leg under it.

Not done: an elbow turned by an angle that is not a quarter cannot have its legs moved. Checked in unit tests of the
doc, tools, engine and ui-egui crates, not in the running app.

After that review's push:

- An attached end is still a focus stop with the Smart Connector tool: the keys reach it, and the pointer takes it
  with Cmd (Ctrl). A press that another connector's handle takes does not move an attached end under it either.
- Dragging the end of a turned elbow commits the route the preview shows, from the legs it is drawn with, and
  setting a turned elbow to the route it has records no undo step.
- A new connector's preview uses the followed connector's radius only when the release will follow it.
- Two pairs of automatic sides that cost the same give the same two places whichever end is first, so Reverse Path
  Direction does not move the ends.
