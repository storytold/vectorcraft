Smart Connectors reroute on their own when the shapes they join move. An end dropped inside a shape, away from its ports, attaches to the whole shape (`port: "auto"`): the connector uses the side that faces its other end and picks again whenever either object moves, scales or turns. The Smart Connector tool's Attach to Whole Shapes option (`float`, on by default) turns this off.

The new Around Shapes route (`route: "orthogonal"`) draws right-angle legs that leave each side port squarely and pass around the two connected objects, 12 pt clear of them or half the gap when they are closer. It does not avoid other objects, and when the two objects overlap it crosses them. Elbow routes are unchanged.

`connector.set {id?, route?, start?, end?}` changes the routing of the given or selected connectors and moves one connector's end to a free point or another port. With a connector selected, dragging one of its ends with the Smart Connector tool does the same on the canvas.

Not checked in the running app: the Control bar's new Around Shapes entry and Attach to Whole Shapes checkbox, and the dashed outline the tool draws around a shape it will attach to.
